use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    str::FromStr,
};

use serde::{Deserialize, Serialize};

use crate::{Hive, RegError, RegResult};

mod canonical;
pub use canonical::fold_units as canonical_fold;
pub use canonical::{
    CanonicalPath, CanonicalRoot, PathResolver, RegView, RemoteRoot, escape_utf16,
    parse_escaped_utf16,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RegPath {
    hive: Hive,
    subkey: String,
}

impl RegPath {
    pub fn new(hive: Hive, subkey: impl Into<String>) -> RegResult<Self> {
        let subkey = subkey.into();
        if subkey.contains('\0')
            || (!subkey.is_empty()
                && subkey
                    .split('\\')
                    .any(|part| part.is_empty() || part == "." || part == ".."))
        {
            return Err(RegError::InvalidPath(subkey));
        }
        Ok(Self { hive, subkey })
    }

    pub fn root(hive: Hive) -> Self {
        Self {
            hive,
            subkey: String::new(),
        }
    }

    pub fn parse(text: &str) -> RegResult<Self> {
        text.parse()
    }

    /// Persisted paths and .reg headers are data, not pasted commands:
    /// never strip trailing spaces or interpret a quote in the key name.
    pub(crate) fn parse_stored(text: &str) -> RegResult<Self> {
        if let Some(prefix) = text.get(..9)
            && prefix.eq_ignore_ascii_case(r"\REGISTRY")
        {
            if text.len() == 9 {
                return Ok(Self::root(Hive::NativeNt));
            }
            if let Some(subkey) = text[9..].strip_prefix('\\') {
                return Self::new(Hive::NativeNt, subkey);
            }
        }
        let (hive, subkey) = text.split_once('\\').unwrap_or((text, ""));
        Self::new(hive.strip_suffix(':').unwrap_or(hive).parse()?, subkey)
    }

    pub const fn hive(&self) -> Hive {
        self.hive
    }
    pub fn subkey(&self) -> &str {
        &self.subkey
    }

    pub fn parent(&self) -> Option<Self> {
        if self.subkey.is_empty() {
            return None;
        }
        let subkey = match self.subkey.rsplit_once('\\') {
            Some((parent, _)) => parent.to_owned(),
            None => String::new(),
        };
        Some(Self {
            hive: self.hive,
            subkey,
        })
    }

    pub fn leaf(&self) -> &str {
        match self.subkey.rsplit('\\').next() {
            Some("") | None => self.hive.full_name(),
            Some(leaf) => leaf,
        }
    }

    pub fn join(&self, relative: &str) -> RegResult<Self> {
        if relative.is_empty() {
            return Err(RegError::InvalidPath("empty child path".into()));
        }
        let subkey = if self.subkey.is_empty() {
            relative.to_owned()
        } else {
            format!(r"{}\{relative}", self.subkey)
        };
        Self::new(self.hive, subkey)
    }

    pub fn mirror_hklm_hkcu(&self) -> Option<Self> {
        let hive = match self.hive {
            Hive::Hklm => Hive::Hkcu,
            Hive::Hkcu => Hive::Hklm,
            _ => return None,
        };
        Some(Self {
            hive,
            subkey: self.subkey.clone(),
        })
    }

    pub fn is_within(&self, ancestor: &Self) -> bool {
        if self.hive != ancestor.hive {
            return false;
        }
        let path = fold_name(&self.subkey);
        let base = fold_name(&ancestor.subkey);
        base.is_empty() || path == base || path.starts_with(&format!("{base}\\"))
    }

    pub(crate) fn components(&self) -> Vec<&str> {
        if self.subkey.is_empty() {
            Vec::new()
        } else {
            self.subkey.split('\\').collect()
        }
    }
}

impl FromStr for RegPath {
    type Err = RegError;

    fn from_str(text: &str) -> RegResult<Self> {
        let mut text = text.trim();
        if text.starts_with('"') || text.starts_with('\'') {
            let quote = text.as_bytes()[0] as char;
            text = text
                .strip_prefix(quote)
                .and_then(|s| s.strip_suffix(quote))
                .ok_or_else(|| RegError::InvalidPath("unmatched path quotes".into()))?;
        }
        for prefix in [r"Microsoft.PowerShell.Core\Registry::", "Registry::"] {
            if text
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            {
                text = &text[prefix.len()..];
                break;
            }
        }
        for prefix in ["Computer\\", "计算机\\"] {
            if text
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            {
                text = &text[prefix.len()..];
                break;
            }
        }
        let text = text.trim_end_matches('\\');
        if text
            .get(..9)
            .is_some_and(|s| s.eq_ignore_ascii_case(r"\REGISTRY"))
        {
            if text.len() == 9 {
                return Ok(Self::root(Hive::NativeNt));
            }
            if let Some(subkey) = text[9..].strip_prefix('\\') {
                return Self::new(Hive::NativeNt, subkey);
            }
        }
        let (hive, subkey) = match text.split_once('\\') {
            Some(pair) => pair,
            None => (text, ""),
        };
        Self::new(hive.strip_suffix(':').unwrap_or(hive).parse()?, subkey)
    }
}

impl TryFrom<String> for RegPath {
    type Error = RegError;
    fn try_from(value: String) -> RegResult<Self> {
        Self::parse_stored(&value)
    }
}
impl From<RegPath> for String {
    fn from(value: RegPath) -> Self {
        value.to_string()
    }
}
impl fmt::Display for RegPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.hive)?;
        if !self.subkey.is_empty() {
            write!(f, r"\{}", self.subkey)?;
        }
        Ok(())
    }
}

pub(crate) fn fold_name(name: &str) -> String {
    // Use the transaction layer's one-scalar fold, never a multi-character
    // expansion (such as sharp s to SS).
    String::from_utf16(&canonical_fold(&name.encode_utf16().collect::<Vec<_>>()))
        .expect("folding a Rust string preserves well-formed UTF-16")
}

impl PartialEq for RegPath {
    fn eq(&self, other: &Self) -> bool {
        self.hive == other.hive && fold_name(&self.subkey) == fold_name(&other.subkey)
    }
}
impl Eq for RegPath {}
impl Ord for RegPath {
    fn cmp(&self, other: &Self) -> Ordering {
        self.hive
            .cmp(&other.hive)
            .then_with(|| fold_name(&self.subkey).cmp(&fold_name(&other.subkey)))
    }
}
impl PartialOrd for RegPath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Hash for RegPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hive.hash(state);
        fold_name(&self.subkey).hash(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_clipboard_and_navigates() {
        let path = RegPath::parse(r#" "计算机\HKLM\Software\Acme\" "#).unwrap();
        assert_eq!(path.to_string(), r"HKEY_LOCAL_MACHINE\Software\Acme");
        assert_eq!(path.leaf(), "Acme");
        assert_eq!(path.parent().unwrap().join("Acme").unwrap(), path);
        assert_eq!(
            RegPath::parse(r"Computer\hkcu").unwrap(),
            RegPath::root(Hive::Hkcu)
        );
        assert!(RegPath::root(Hive::Hkcu).parent().is_none());
        assert_eq!(
            RegPath::parse(r"\Registry\Machine\SAM").unwrap().hive(),
            Hive::NativeNt
        );
    }

    #[test]
    fn parses_module_qualified_powershell_registry_provider() {
        let expected = RegPath::parse(r"HKLM\Software\Regis").unwrap();
        for text in [
            r"Microsoft.PowerShell.Core\Registry::HKEY_LOCAL_MACHINE\Software\Regis",
            r"microsoft.powershell.core\registry::HKLM\Software\Regis",
            r#""Microsoft.PowerShell.Core\Registry::HKEY_LOCAL_MACHINE\Software\Regis""#,
        ] {
            assert_eq!(RegPath::parse(text).unwrap(), expected);
        }
    }

    #[test]
    fn quoted_paths_preserve_key_whitespace() {
        for text in [
            r#""HKLM:\Software\Regis ""#,
            r#"'HKLM:\Software\Regis '"#,
            r#"  "HKLM:\Software\Regis "  "#,
        ] {
            assert_eq!(RegPath::parse(text).unwrap().subkey(), "Software\\Regis ");
        }
    }

    #[test]
    fn rejects_bad_paths_and_deserialization_cannot_bypass_validation() {
        for text in [
            "",
            "HKXX",
            r"HKCU\\Test",
            "HKCU\\\0",
            "\"HKCU",
            r"HKCU\..\SAM",
        ] {
            assert!(RegPath::parse(text).is_err(), "{text}");
        }
        assert!(serde_json::from_str::<RegPath>(r#""HKCU\\..\\SAM""#).is_err());
    }

    #[test]
    fn identity_and_ancestry_are_case_insensitive_and_component_bounded() {
        let base = RegPath::parse(r"HKLM\Software").unwrap();
        assert_eq!(base, RegPath::parse(r"hklm\SOFTWARE").unwrap());
        assert!(base.join("X").unwrap().is_within(&base));
        assert!(
            !RegPath::parse(r"HKLM\SoftwareElse")
                .unwrap()
                .is_within(&base)
        );
    }
}
