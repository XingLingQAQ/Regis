//! Ephemeral, value-only reconciliation for a frozen three-way review.
//! A draft is deliberately neither a CapturedState nor a write operation.
use super::{CapturedState, RawValue};
use crate::{CanonicalPath, path::canonical_fold};

const MAX_CHANGES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReviewSource {
    Before,
    Desired,
    Current,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DraftBlock {
    Unverified,
    TopologyOrSecurity,
    TooManyChanges,
}

/// Borrow the three values by reference. None represents an absent value, not
/// an empty/default value. No Debug/Serialize to keep sensitive data out of logs.
pub struct ValueReview<'a> {
    pub path: &'a CanonicalPath,
    pub before: Option<&'a RawValue>,
    pub desired: Option<&'a RawValue>,
    pub current: Option<&'a RawValue>,
    conflict: bool,
    selection: Option<ReviewSource>,
}

impl<'a> ValueReview<'a> {
    pub fn selection(&self) -> Option<ReviewSource> {
        self.selection
    }
    pub fn conflict(&self) -> bool {
        self.conflict
    }

    /// Outer None: unresolved. Inner None: the selected side lacks this value.
    pub fn proposed(&self) -> Option<Option<&'a RawValue>> {
        self.selection.map(|source| match source {
            ReviewSource::Before => self.before,
            ReviewSource::Desired => self.desired,
            ReviewSource::Current => self.current,
        })
    }
}

pub struct ValueDraft<'a> {
    changes: Vec<ValueReview<'a>>,
}

impl<'a> ValueDraft<'a> {
    pub fn changes(&self) -> &[ValueReview<'a>] {
        &self.changes
    }

    pub fn unresolved(&self) -> usize {
        self.changes
            .iter()
            .filter(|row| row.selection.is_none())
            .count()
    }

    /// Choosing a side changes only the review. No backend, approval, journal,
    /// or commit capability is held here. Non-conflicting rows are immutable.
    pub fn choose(&mut self, index: usize, side: Option<ReviewSource>) -> bool {
        let Some(row) = self.changes.get_mut(index).filter(|row| row.conflict) else {
            return false;
        };
        row.selection = side;
        true
    }

    pub fn inspect(
        before: &'a CapturedState,
        desired: &'a CapturedState,
        current: &'a CapturedState,
    ) -> Result<Self, DraftBlock> {
        for image in [before, desired, current] {
            if image.validate_normalized().is_err()
                || image.roots.is_empty()
                || !image.losses.unreadable_subtrees.is_empty()
                || !image.losses.acl.is_empty()
                || !image.losses.last_write_time.is_empty()
                || image.keys.iter().any(|k| {
                    k.acl.as_ref().is_none_or(Vec::is_empty) || k.last_write_time.is_none()
                })
            {
                return Err(DraftBlock::Unverified);
            }
            if image.roots != before.roots || image.keys.len() != before.keys.len() {
                return Err(DraftBlock::TopologyOrSecurity);
            }
        }
        let mut changes = Vec::new();
        for ((a, b), c) in before.keys.iter().zip(&desired.keys).zip(&current.keys) {
            if [b, c].iter().any(|k| {
                k.path != a.path
                    || k.path.subkey != a.path.subkey
                    || k.acl != a.acl
                    || k.class_name != a.class_name
            }) {
                return Err(DraftBlock::TopologyOrSecurity);
            }
            // Three sorted cursors keep extra memory proportional to changes,
            // never to the size of an unchanged binary value.
            let mut aa = a.values.iter().peekable();
            let mut bb = b.values.iter().peekable();
            let mut cc = c.values.iter().peekable();
            loop {
                let identifiers = [aa.peek(), bb.peek(), cc.peek()]
                    .map(|v| v.map(|item| canonical_fold(&item.name)));
                let Some(first) = identifiers.iter().flatten().min() else {
                    break;
                };
                let [take_a, take_b, take_c] =
                    identifiers.each_ref().map(|id| id.as_ref() == Some(first));
                let left = take_a.then(|| aa.next()).flatten();
                let intended = take_b.then(|| bb.next()).flatten();
                let live = take_c.then(|| cc.next()).flatten();
                if left == intended && live == left {
                    continue;
                }
                let selection = if live == intended || left == intended {
                    Some(ReviewSource::Current)
                } else if live == left {
                    Some(ReviewSource::Desired)
                } else {
                    None
                };
                if changes.len() == MAX_CHANGES {
                    return Err(DraftBlock::TooManyChanges);
                }
                changes.push(ValueReview {
                    path: &a.path,
                    before: left,
                    desired: intended,
                    current: live,
                    conflict: selection.is_none(),
                    selection,
                });
            }
        }
        Ok(Self { changes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        RegBackend, RegValueData,
        pipeline::tests::{MemoryBackend, path},
    };

    fn item(name: &str, n: u32) -> RawValue {
        RawValue {
            name: name.encode_utf16().collect(),
            data: RegValueData::Dword(n),
        }
    }
    fn image(values: Vec<RawValue>) -> CapturedState {
        let mut state = MemoryBackend::seeded()
            .capture(&[path(r"Software\Acme")])
            .unwrap();
        state.keys[0].values = values;
        state.normalize().unwrap();
        state
    }

    #[test]
    fn disjoint_changes_and_identical_edits_keep_the_right_side() {
        let before = image(vec![item("base", 1), item("same", 2)]);
        let desired = image(vec![item("base", 5), item("same", 4)]);
        let live = image(vec![item("base", 1), item("extra", 9), item("same", 4)]);
        let mut draft = ValueDraft::inspect(&before, &desired, &live).unwrap();
        assert_eq!(draft.changes().len(), 3);
        assert_eq!(draft.unresolved(), 0);
        assert_eq!(draft.changes()[0].selection(), Some(ReviewSource::Desired));
        assert_eq!(draft.changes()[1].selection(), Some(ReviewSource::Current));
        assert_eq!(draft.changes()[2].selection(), Some(ReviewSource::Current));
        assert!(!draft.choose(0, Some(ReviewSource::Before)));
        assert!(!draft.choose(99, None));
        assert!(std::ptr::eq(
            draft.changes()[0].proposed().unwrap().unwrap(),
            &desired.keys[0].values[0]
        ));
    }

    #[test]
    fn explicit_choices_are_reversible_and_absence_is_not_unresolved() {
        let before = image(vec![item("", 1), item("Name", 5)]);
        let desired = image(vec![item("", 2)]);
        let live = image(vec![item("", 3), item("name", 7)]);
        let frozen = live.clone();
        let mut draft = ValueDraft::inspect(&before, &desired, &live).unwrap();
        assert_eq!(draft.unresolved(), 2);
        assert_eq!(draft.changes()[1].proposed(), None);
        assert!(draft.choose(1, Some(ReviewSource::Desired)));
        assert_eq!(draft.changes()[1].proposed(), Some(None));
        assert!(draft.choose(0, Some(ReviewSource::Before)));
        assert_eq!(draft.changes()[0].proposed(), Some(Some(&item("", 1))));
        assert_eq!(draft.unresolved(), 0);
        assert!(draft.choose(1, Some(ReviewSource::Current)));
        assert_eq!(draft.changes()[1].proposed(), Some(Some(&item("name", 7))));
        assert!(draft.choose(1, None));
        assert_eq!(draft.unresolved(), 1);
        assert_eq!(live, frozen);
    }

    #[test]
    fn no_proposal_for_changed_scope_incomplete_image_or_security() {
        let base = image(vec![item("x", 5)]);
        for bad in 0..7 {
            let mut other = base.clone();
            match bad {
                0 => other.keys[0].acl = None,
                1 => other.keys[0].acl = Some(vec![99]),
                2 => other.keys[0].class_name.push(9),
                3 => other.keys.clear(),
                4 => other.keys[0].last_write_time = None,
                5 => other.keys[0].values.push(item("X", 55)),
                _ => other.roots[0].view = crate::RegView::Bits32,
            }
            assert!(ValueDraft::inspect(&base, &base, &other).is_err());
        }
    }

    #[test]
    fn draft_never_silently_truncates() {
        let base = image(vec![]);
        let values = (0..=MAX_CHANGES)
            .map(|i| item(&format!("a{i}"), 1))
            .collect();
        let live = image(values);
        assert!(matches!(
            ValueDraft::inspect(&base, &base, &live),
            Err(DraftBlock::TooManyChanges)
        ));
    }
}
