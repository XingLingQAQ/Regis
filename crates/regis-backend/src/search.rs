use crate::{CancellationToken, RegistryReader, traversal};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegResult, RegType, RegValueData,
    backend::{SearchPattern, SearchScope},
    path::escape_utf16,
};
use std::{
    borrow::Cow,
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Debug, Clone)]
pub enum DataPattern {
    Text(SearchPattern),
    Hex(Vec<u8>),
    Utf16(Vec<u16>),
}
#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub roots: Vec<CanonicalPath>,
    pub pattern: DataPattern,
    pub scope: SearchScope,
    pub types: Vec<RegType>,
}
impl SearchQuery {
    pub fn all_roots(
        machine: CanonicalPath,
        users: impl IntoIterator<Item = CanonicalPath>,
        pattern: DataPattern,
        scope: SearchScope,
    ) -> RegResult<Self> {
        if machine.root != CanonicalRoot::Hklm || !machine.subkey.is_empty() {
            return Err(regis_core::RegError::InvalidPath(
                "all-roots search requires HKLM and explicit HKU SID roots".into(),
            ));
        }
        let mut roots = vec![machine];
        for user in users {
            if !matches!(user.root, CanonicalRoot::Hku(_)) || !user.subkey.is_empty() {
                return Err(regis_core::RegError::InvalidPath(
                    "all-roots search accepts HKU SID roots only".into(),
                ));
            }
            roots.push(user);
        }
        let identities: std::collections::BTreeSet<_> = roots
            .iter()
            .filter_map(|p| match &p.root {
                CanonicalRoot::Hku(sid) => Some((sid.to_uppercase(), p.view)),
                _ => None,
            })
            .collect();
        roots.retain(|p| match &p.root {
            CanonicalRoot::Hku(sid) => {
                let sid = sid.to_uppercase();
                let alias = if sid == ".DEFAULT" {
                    Some("S-1-5-18")
                } else {
                    sid.strip_suffix("_CLASSES")
                };
                !alias.is_some_and(|base| identities.contains(&(base.to_owned(), p.view)))
            }
            _ => true,
        });
        roots.sort();
        roots.dedup();
        Ok(Self {
            roots,
            pattern,
            scope,
            types: vec![],
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchTarget {
    Key,
    ValueName(Vec<u16>),
    ValueData { name: Vec<u16>, reg_type: RegType },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub path: CanonicalPath,
    pub target: SearchTarget,
    pub preview: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchSummary {
    pub hits: usize,
    pub cancelled: bool,
}
pub struct ParallelSearcher<'a> {
    backend: &'a dyn RegistryReader,
}
impl<'a> ParallelSearcher<'a> {
    pub fn new(backend: &'a dyn RegistryReader) -> Self {
        Self { backend }
    }
    pub fn search(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
        on_hit: impl Fn(SearchHit) + Sync,
    ) -> RegResult<SearchSummary> {
        self.search_impl(query, cancel, on_hit, false)
            .map(|(s, _)| s)
    }

    /// Retain successful hits, reporting the number of omitted entries. Library
    /// callers using search() still receive the first access error.
    pub fn search_interactive(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
        on_hit: impl Fn(SearchHit) + Sync,
    ) -> RegResult<(SearchSummary, usize)> {
        self.search_impl(query, cancel, on_hit, true)
    }

    fn search_impl(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
        on_hit: impl Fn(SearchHit) + Sync,
        interactive: bool,
    ) -> RegResult<(SearchSummary, usize)> {
        let regex = match &query.pattern {
            DataPattern::Text(p) => Some(p.compile()?),
            _ => None,
        };
        let bytes = match &query.pattern {
            DataPattern::Hex(bytes) => Cow::Borrowed(bytes.as_slice()),
            DataPattern::Utf16(units) => Cow::Owned(
                units
                    .iter()
                    .flat_map(|u| u.to_le_bytes())
                    .collect::<Vec<_>>(),
            ),
            DataPattern::Text(_) => Cow::Borrowed(&[][..]),
        };
        let hits = AtomicUsize::new(0);
        let visit = |path: &CanonicalPath, values: &[regis_core::tx::RawValue]| {
            let emit = |target, preview| {
                hits.fetch_add(1, Ordering::Relaxed);
                on_hit(SearchHit {
                    path: path.clone(),
                    target,
                    preview,
                });
            };
            if query.types.is_empty()
                && matches!(query.scope, SearchScope::Keys | SearchScope::All)
                && regex
                    .as_ref()
                    .is_some_and(|r| r.is_match(&escape_utf16(crate::util::leaf(path))))
            {
                emit(SearchTarget::Key, escape_utf16(crate::util::leaf(path)));
            }
            for value in values {
                cancel.check()?;
                if !query.types.is_empty() && !query.types.contains(&value.data.reg_type()) {
                    continue;
                }
                if matches!(query.scope, SearchScope::ValueNames | SearchScope::All)
                    && regex
                        .as_ref()
                        .is_some_and(|r| r.is_match(&escape_utf16(&value.name)))
                {
                    emit(
                        SearchTarget::ValueName(value.name.clone()),
                        escape_utf16(&value.name),
                    );
                }
                if matches!(query.scope, SearchScope::ValueData | SearchScope::All) {
                    let matched = match &regex {
                        Some(regex) => regex.is_match(&search_text(&value.data)),
                        None => {
                            bytes.is_empty()
                                || value
                                    .data
                                    .to_raw()
                                    .windows(bytes.len())
                                    .any(|w| w == bytes.as_ref())
                        }
                    };
                    if matched {
                        emit(
                            SearchTarget::ValueData {
                                name: value.name.clone(),
                                reg_type: value.data.reg_type(),
                            },
                            if interactive {
                                preview(&value.data)
                            } else {
                                value.data.display_escaped()
                            },
                        );
                    }
                }
            }
            Ok(())
        };
        let mut skipped = 0;
        let result = if interactive {
            traversal::walk_interactive(
                self.backend,
                &query.roots,
                cancel,
                !matches!(query.scope, SearchScope::Keys),
                &visit,
                &mut skipped,
            )
        } else {
            traversal::walk(self.backend, &query.roots, cancel, &visit)
        };
        match result {
            Err(regis_core::RegError::Io(e))
                if e.kind() == std::io::ErrorKind::Interrupted && cancel.is_cancelled() => {}
            other => other?,
        }
        Ok((
            SearchSummary {
                hits: hits.load(Ordering::Relaxed),
                cancelled: cancel.is_cancelled(),
            },
            skipped,
        ))
    }
}

// Match against the full data, but don't materialize an entire hex dump for
// each visible row. Limit bytes/code units before conversion to text.
fn preview(data: &RegValueData) -> String {
    use RegValueData::*;
    const LIMIT: usize = 160;
    match data {
        Binary(bytes)
        | ResourceList(bytes)
        | None(bytes)
        | Raw { bytes, .. }
        | Unknown { bytes, .. }
            if bytes.len() > LIMIT =>
        {
            format!(
                "{}… ({} bytes)",
                Binary(bytes[..LIMIT].to_vec()).display_escaped(),
                bytes.len()
            )
        }
        Sz(u) | ExpandSz(u) | Link(u) if u.len() > LIMIT => {
            format!("{}…", escape_utf16(&u[..LIMIT]))
        }
        MultiSz(parts) => {
            let mut left = LIMIT;
            let mut result = String::new();
            for part in parts {
                if left == 0 {
                    result.push('…');
                    break;
                }
                let n = part.len().min(left);
                if !result.is_empty() {
                    result.push_str(", ");
                }
                result.push_str(&escape_utf16(&part[..n]));
                if n < part.len() {
                    result.push('…');
                    break;
                }
                left = left.saturating_sub(n + 1);
            }
            result
        }
        _ => data.display_escaped(),
    }
}
fn search_text(data: &RegValueData) -> String {
    match data {
        RegValueData::Sz(u) | RegValueData::ExpandSz(u) | RegValueData::Link(u) => {
            escape_utf16(u.strip_suffix(&[0]).unwrap_or(u))
        }
        RegValueData::MultiSz(strings) => strings
            .iter()
            .map(|u| escape_utf16(u))
            .collect::<Vec<_>>()
            .join("\n"),
        RegValueData::Binary(bytes) => {
            let units: Vec<_> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            format!("{}\n{}", data.display_escaped(), escape_utf16(&units))
        }
        _ => data.display_escaped(),
    }
}
