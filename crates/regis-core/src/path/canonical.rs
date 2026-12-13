use crate::{Hive, RegError, RegPath, RegResult, model::TargetStatus};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RegView {
    Bits64,
    Bits32,
}

impl RegView {
    pub const fn toggled(self) -> Self {
        match self {
            Self::Bits64 => Self::Bits32,
            Self::Bits32 => Self::Bits64,
        }
    }

    pub const fn access_flag(self) -> u32 {
        match self {
            Self::Bits64 => 0x0100,
            Self::Bits32 => 0x0200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteRoot {
    Hklm,
    Hku(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanonicalRoot {
    Hklm,
    Hku(String),
    OfflineHive(String),
    Remote {
        machine: String,
        machine_guid: String,
        root: RemoteRoot,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanonicalPath {
    pub root: CanonicalRoot,
    pub view: RegView,
    pub subkey: Vec<u16>,
}

impl CanonicalPath {
    pub fn new(root: CanonicalRoot, view: RegView, subkey: Vec<u16>) -> RegResult<Self> {
        let path = Self { root, view, subkey };
        path.validate()?;
        Ok(path)
    }

    pub fn validate(&self) -> RegResult<()> {
        let component = |s: &str| !s.is_empty() && !s.contains(['\\', '\0']);
        let valid_root = match &self.root {
            CanonicalRoot::Hklm => true,
            CanonicalRoot::Hku(sid) | CanonicalRoot::OfflineHive(sid) => component(sid),
            CanonicalRoot::Remote {
                machine,
                machine_guid,
                root,
            } => {
                component(machine)
                    && component(machine_guid)
                    && match root {
                        RemoteRoot::Hklm => true,
                        RemoteRoot::Hku(sid) => component(sid),
                    }
            }
        };
        if !valid_root || (!self.subkey.is_empty() && self.components().any(|s| s.is_empty())) {
            return Err(RegError::InvalidPath(self.to_string()));
        }
        Ok(())
    }

    pub fn components(&self) -> impl Iterator<Item = &[u16]> {
        self.subkey
            .split(|u| *u == 92)
            .filter(|_| !self.subkey.is_empty())
    }

    pub fn parent(&self) -> Option<Self> {
        if self.subkey.is_empty() {
            return None;
        }
        let length = self.subkey.iter().rposition(|u| *u == 92).unwrap_or(0);
        Some(Self {
            root: self.root.clone(),
            view: self.view,
            subkey: self.subkey[..length].to_vec(),
        })
    }

    pub fn join(&self, relative: &[u16]) -> RegResult<Self> {
        if relative.is_empty() {
            return Err(RegError::InvalidPath("empty child path".into()));
        }
        let mut subkey = self.subkey.clone();
        if !subkey.is_empty() {
            subkey.push(92);
        }
        subkey.extend_from_slice(relative);
        Self::new(self.root.clone(), self.view, subkey)
    }

    pub fn is_within(&self, ancestor: &Self) -> bool {
        let path = fold_units(&self.subkey);
        let base = fold_units(&ancestor.subkey);
        self.root_identity() == ancestor.root_identity()
            && self.view == ancestor.view
            && (base.is_empty()
                || path == base
                || (path.starts_with(&base) && path.get(base.len()) == Some(&92)))
    }

    fn root_identity(&self) -> (u8, Vec<String>) {
        match &self.root {
            CanonicalRoot::Hklm => (0, vec![]),
            CanonicalRoot::Hku(sid) => (1, vec![sid.to_uppercase()]),
            CanonicalRoot::OfflineHive(id) => (2, vec![id.to_uppercase()]),
            CanonicalRoot::Remote {
                machine,
                machine_guid,
                root,
            } => {
                let mut identity = vec![machine.to_uppercase(), machine_guid.to_uppercase()];
                match root {
                    RemoteRoot::Hklm => (3, identity),
                    RemoteRoot::Hku(sid) => {
                        identity.push(sid.to_uppercase());
                        (4, identity)
                    }
                }
            }
        }
    }
}

pub fn fold_units(units: &[u16]) -> Vec<u16> {
    let mut result = Vec::new();
    for c in char::decode_utf16(units.iter().copied()) {
        match c {
            Ok(c) => {
                let mut upper = c.to_uppercase();
                let first = upper
                    .next()
                    .expect("uppercase contains at least one character");
                let mapped = if upper.next().is_none() { first } else { c };
                result.extend_from_slice(mapped.encode_utf16(&mut [0; 2]));
            }
            Err(e) => result.push(e.unpaired_surrogate()),
        }
    }
    result
}

impl PartialEq for CanonicalPath {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for CanonicalPath {}
impl Ord for CanonicalPath {
    fn cmp(&self, other: &Self) -> Ordering {
        self.root_identity()
            .cmp(&other.root_identity())
            .then(self.view.cmp(&other.view))
            .then_with(|| fold_units(&self.subkey).cmp(&fold_units(&other.subkey)))
    }
}
impl PartialOrd for CanonicalPath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Hash for CanonicalPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.root_identity().hash(state);
        self.view.hash(state);
        fold_units(&self.subkey).hash(state);
    }
}
impl fmt::Display for CanonicalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.root {
            CanonicalRoot::Hklm => f.write_str("HKLM")?,
            CanonicalRoot::Hku(sid) => write!(f, "HKU\\{sid}")?,
            CanonicalRoot::OfflineHive(id) => write!(f, "OFFLINE\\{id}")?,
            CanonicalRoot::Remote {
                machine,
                machine_guid,
                root,
            } => write!(f, "\\\\{machine} [{machine_guid}] {root:?}")?,
        }
        if !self.subkey.is_empty() {
            write!(f, "\\{}", escape_utf16(&self.subkey))?;
        }
        write!(f, " [{:?}]", self.view)
    }
}

pub fn escape_utf16(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|c| match c {
            Ok('\0') => "`0".into(),
            Ok('`') => "``".into(),
            Ok(c) if c.is_control() => format!("`u{{{:04X}}}", c as u32),
            Ok(c) => c.to_string(),
            Err(e) => format!("`u{{{:04X}}}", e.unpaired_surrogate()),
        })
        .collect()
}

pub fn parse_escaped_utf16(text: &str) -> RegResult<Vec<u16>> {
    let mut result = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '`' {
            result.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            continue;
        }
        match chars.next() {
            Some('`') => result.push(96),
            Some('0') => result.push(0),
            Some('u') if chars.next() == Some('{') => {
                let digits: String = chars.by_ref().take(4).collect();
                if digits.len() != 4
                    || !digits.bytes().all(|b| b.is_ascii_hexdigit())
                    || chars.next() != Some('}')
                {
                    return Err(RegError::parse(
                        "UTF-16 escape requires exactly four hex digits: `u{XXXX}",
                    ));
                }
                result.push(
                    u16::from_str_radix(&digits, 16).map_err(|e| RegError::parse(e.to_string()))?,
                );
            }
            _ => return Err(RegError::parse("invalid backtick escape")),
        }
    }
    Ok(result)
}

pub struct PathResolver {
    pub current_user_sid: String,
}

impl PathResolver {
    pub fn resolve(
        &self,
        path: &RegPath,
        view: RegView,
        mut status: impl FnMut(&CanonicalPath) -> RegResult<TargetStatus>,
    ) -> RegResult<CanonicalPath> {
        let units: Vec<u16> = path.subkey().encode_utf16().collect();
        self.resolve_units(path.hive(), units, view, &mut status)
    }

    pub fn resolve_display(
        &self,
        text: &str,
        view: RegView,
        mut status: impl FnMut(&CanonicalPath) -> RegResult<TargetStatus>,
    ) -> RegResult<CanonicalPath> {
        let path = RegPath::parse(text)?;
        self.resolve_units(
            path.hive(),
            parse_escaped_utf16(path.subkey())?,
            view,
            &mut status,
        )
    }

    fn resolve_units(
        &self,
        hive: Hive,
        units: Vec<u16>,
        view: RegView,
        status: &mut impl FnMut(&CanonicalPath) -> RegResult<TargetStatus>,
    ) -> RegResult<CanonicalPath> {
        let make = |root, subkey| CanonicalPath::new(root, view, subkey);
        match hive {
            Hive::Hklm => make(CanonicalRoot::Hklm, units),
            Hive::Hkcu => make(CanonicalRoot::Hku(self.current_user_sid.clone()), units),
            Hive::Hkcr => {
                let mut subkey: Vec<u16> = "Software\\Classes".encode_utf16().collect();
                if !units.is_empty() {
                    subkey.push(92);
                    subkey.extend(units);
                }
                let user = make(CanonicalRoot::Hku(self.current_user_sid.clone()), subkey)?;
                match status(&user)? {
                    TargetStatus::Exists => Ok(user),
                    TargetStatus::Missing => make(CanonicalRoot::Hklm, user.subkey),
                    TargetStatus::Unknown => Err(RegError::UnknownTarget(user.to_string())),
                }
            }
            Hive::Hkcc => {
                let mut subkey: Vec<u16> = "SYSTEM\\CurrentControlSet\\Hardware Profiles\\Current"
                    .encode_utf16()
                    .collect();
                if !units.is_empty() {
                    subkey.push(92);
                    subkey.extend(units);
                }
                make(CanonicalRoot::Hklm, subkey)
            }
            Hive::Hku | Hive::OfflineHive | Hive::NativeNt => {
                let (first, tail) = match units.iter().position(|u| *u == 92) {
                    Some(i) => (&units[..i], units[i + 1..].to_vec()),
                    None => (units.as_slice(), vec![]),
                };
                let first =
                    String::from_utf16(first).map_err(|e| RegError::InvalidPath(e.to_string()))?;
                match hive {
                    Hive::Hku => make(CanonicalRoot::Hku(first), tail),
                    Hive::OfflineHive => make(CanonicalRoot::OfflineHive(first), tail),
                    _ if first.eq_ignore_ascii_case("MACHINE") => make(CanonicalRoot::Hklm, tail),
                    _ if first.eq_ignore_ascii_case("USER") => {
                        self.resolve_units(Hive::Hku, tail, view, status)
                    }
                    _ => Err(RegError::InvalidPath(
                        "unrecognized kernel registry mount".into(),
                    )),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_code_units_and_mixed_sequences_round_trip() {
        for unit in 0..=u16::MAX {
            assert_eq!(parse_escaped_utf16(&escape_utf16(&[unit])).unwrap(), [unit]);
        }
        let raw = [0, 96, 92, 47, 0xD800, 0xDC00, 0xDFFF, 10, 0xFFFF];
        assert_eq!(parse_escaped_utf16(&escape_utf16(&raw)).unwrap(), raw);
        for bad in ["`", "`x", "`u{}", "`u{123}", "`u{12345}", "`u{ZZZZ}"] {
            assert!(parse_escaped_utf16(bad).is_err());
        }
    }

    #[test]
    fn aliases_views_and_slashes() {
        let resolver = PathResolver {
            current_user_sid: "S-1-5-18".into(),
        };
        let resolve = |text| {
            resolver
                .resolve_display(text, RegView::Bits32, |_| Ok(TargetStatus::Missing))
                .unwrap()
        };
        let expected = resolve(r"HKLM:\SOFTWARE\A/B");
        assert_eq!(
            resolve(r#""Registry::HKEY_LOCAL_MACHINE\SOFTWARE\A/B""#),
            expected
        );
        assert_eq!(resolve(r"计算机\HKLM\SOFTWARE\A/B"), expected);
        assert_eq!(resolve(r"\REGISTRY\MACHINE\SOFTWARE\A/B"), expected);
        assert_eq!(
            expected.subkey,
            "SOFTWARE\\A/B".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(expected.view.access_flag(), 0x200);
        assert_eq!(RegView::Bits32.toggled(), RegView::Bits64);
        assert_eq!(
            resolve(r"\REGISTRY\USER\S-1-5-18\Test"),
            resolve(r"HKCU\Test")
        );
        assert_eq!(
            resolve(r"HKCC\X"),
            resolve(r"HKLM\SYSTEM\CurrentControlSet\Hardware Profiles\Current\X")
        );
    }

    #[test]
    fn hkcr_resolves_each_key_and_propagates_unknown_and_errors() {
        let r = PathResolver {
            current_user_sid: "S-1-5-18".into(),
        };
        for state in [TargetStatus::Exists, TargetStatus::Missing] {
            let p = r
                .resolve_display(r"HKCR\CLSID", RegView::Bits64, |_| Ok(state))
                .unwrap();
            assert_eq!(
                p.root,
                if state == TargetStatus::Exists {
                    CanonicalRoot::Hku("S-1-5-18".into())
                } else {
                    CanonicalRoot::Hklm
                }
            );
        }
        assert!(matches!(
            r.resolve_display("HKCR", RegView::Bits64, |_| Ok(TargetStatus::Unknown)),
            Err(RegError::UnknownTarget(_))
        ));
        assert!(matches!(
            r.resolve_display("HKCR", RegView::Bits64, |_| Err(RegError::AccessDenied(
                "classes".into()
            ))),
            Err(RegError::AccessDenied(_))
        ));
    }

    #[test]
    fn canonical_identity_preserves_raw_units_and_remote_identity() {
        let path = CanonicalPath::new(
            CanonicalRoot::Hku("sid".into()),
            RegView::Bits64,
            vec![0xD800, 0, 65],
        )
        .unwrap();
        let mut other = path.clone();
        other.subkey[2] = 97;
        assert_eq!(path, other);
        assert_eq!(
            serde_json::from_str::<CanonicalPath>(&serde_json::to_string(&path).unwrap())
                .unwrap()
                .subkey,
            path.subkey
        );
        other.view = RegView::Bits32;
        assert_ne!(path, other);
        let a = CanonicalPath::new(
            CanonicalRoot::Remote {
                machine: "pc".into(),
                machine_guid: "one".into(),
                root: RemoteRoot::Hklm,
            },
            RegView::Bits64,
            vec![],
        )
        .unwrap();
        let mut b = a.clone();
        b.root = CanonicalRoot::Remote {
            machine: "pc".into(),
            machine_guid: "two".into(),
            root: RemoteRoot::Hklm,
        };
        assert_ne!(a, b);
    }
}
