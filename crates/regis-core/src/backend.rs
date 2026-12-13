use serde::{Deserialize, Serialize};
use std::borrow::Cow;

use crate::{
    RegPath, RegResult, RegType, RegValue,
    model::TargetStatus,
    path::CanonicalPath,
    tx::{CapturedState, RawValue},
};

pub trait RegReadBackend: Send + Sync {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>>;
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>>;
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<crate::model::KeyMeta>;
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue>;
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<crate::model::AclSummary>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalKeyNode {
    pub path: CanonicalPath,
    pub meta: crate::model::KeyMeta,
}

/// Trusted adapter boundary. Application writes must go through WritePipeline.
/// Capture must distinguish missing from unreadable, report partial trees, and never follow registry links.
pub trait RegBackend: Send + Sync {
    fn target_status(&self, path: &CanonicalPath) -> RegResult<TargetStatus>;
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState>;
    fn restore_capabilities(&self) -> RestoreCapabilities;
    /// Preflight an entire tree before any destructive action; adapters may add
    /// platform-specific checks but must not modify the target here.
    fn validate_restore(&self, state: &CapturedState) -> RegResult<()> {
        state.validate_for_restore()
    }
    fn set_value(&self, path: &CanonicalPath, value: &RawValue) -> RegResult<()>;
    fn delete_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<()>;
    /// Must require an existing parent; no implicit ancestor creation.
    fn create_key(&self, path: &CanonicalPath) -> RegResult<()>;
    fn delete_key_tree(&self, path: &CanonicalPath) -> RegResult<()>;
    fn rename_key(&self, source: &CanonicalPath, target: &CanonicalPath) -> RegResult<()>;
    /// Replace only the listed roots, preserving supported metadata. Partial failure is an error.
    fn restore(&self, state: &CapturedState) -> RegResult<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreCapabilities {
    pub acl: bool,
    pub last_write_time: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchPattern {
    Literal {
        text: String,
        case_sensitive: bool,
    },
    Regex {
        expression: String,
        case_sensitive: bool,
    },
}

impl SearchPattern {
    pub fn compile(&self) -> RegResult<regex::Regex> {
        let (expression, case_sensitive) = match self {
            Self::Literal {
                text,
                case_sensitive,
            } => (Cow::Owned(regex::escape(text)), *case_sensitive),
            Self::Regex {
                expression,
                case_sensitive,
            } => (Cow::Borrowed(expression.as_str()), *case_sensitive),
        };
        Ok(regex::RegexBuilder::new(&expression)
            .case_insensitive(!case_sensitive)
            .build()?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchScope {
    Keys,
    ValueNames,
    ValueData,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub root: RegPath,
    pub pattern: SearchPattern,
    pub scope: SearchScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchTarget {
    Key,
    ValueName { name: String },
    ValueData { name: String, reg_type: RegType },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub path: RegPath,
    pub target: SearchTarget,
    pub preview: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinterTarget {
    Key,
    Value { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinterIssue {
    pub path: RegPath,
    pub target: LinterTarget,
    pub severity: IssueSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BloatEntry {
    pub path: RegPath,
    pub value_bytes: u64,
    pub subtree_bytes: u64,
    pub value_count: u64,
    pub subkey_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WatchChange {
    KeyCreated,
    KeyDeleted,
    KeyRenamed { new_path: RegPath },
    ValueSet { value: RegValue },
    ValueDeleted { name: String },
    SubtreeInvalidated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEvent {
    pub path: RegPath,
    pub timestamp_filetime: u64,
    pub change: WatchChange,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_patterns_validate_and_escape_literals() {
        let pattern = SearchPattern::Literal {
            text: "[Test].exe".into(),
            case_sensitive: false,
        };
        assert!(pattern.compile().unwrap().is_match("[test].EXE"));
        assert!(!pattern.compile().unwrap().is_match("T.exe"));
        assert!(
            SearchPattern::Regex {
                expression: "[".into(),
                case_sensitive: true
            }
            .compile()
            .is_err()
        );
    }

    #[test]
    fn trait_is_object_safe_send_and_sync() {
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn RegBackend>();
        let event = WatchEvent {
            path: RegPath::parse(r"HKCU\Test").unwrap(),
            timestamp_filetime: 123,
            change: WatchChange::ValueDeleted {
                name: String::new(),
            },
        };
        assert_eq!(
            serde_json::from_str::<WatchEvent>(&serde_json::to_string(&event).unwrap()).unwrap(),
            event
        );
    }
}
