use crate::{
    error::{McpError, McpResult},
    policy::McpConfig,
};
use regis_core::{
    CanonicalPath, Hive, RegError, RegPath, RegReadBackend, RegView,
    backend::CanonicalKeyNode,
    model::{KeyMeta, TargetStatus},
    path::{PathResolver, escape_utf16, parse_escaped_utf16},
    tx::{RawValue, WriteOperation},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

pub const MAX_SNAPSHOT_KEYS: usize = 10_000;
pub const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DELETE_KEYS: usize = 100;
pub const REDACTED: &str = "<已隐藏>";

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum TargetPath {
    Display(String),
    Canonical(CanonicalPath),
}

pub(crate) fn default_view() -> RegView {
    RegView::Bits64
}

pub(crate) struct Registry {
    backend: Arc<dyn RegReadBackend>,
    resolver: PathResolver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct TreeKey {
    pub path: CanonicalPath,
    pub meta: KeyMeta,
    pub values: Vec<RawValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VisibleValue {
    pub name: Vec<u16>,
    pub type_code: u32,
    pub data: VisibleData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum VisibleData {
    Bytes(Vec<u8>),
    Hidden(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SnapshotKey {
    pub path: CanonicalPath,
    pub meta: KeyMeta,
    pub values: Vec<VisibleValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub root: CanonicalPath,
    pub keys: Vec<SnapshotKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) enum Before {
    Value {
        meta: KeyMeta,
        value: Option<RawValue>,
    },
    Tree(Vec<TreeKey>),
    MissingKey {
        parent: KeyMeta,
    },
}

impl Before {
    pub(crate) fn same_preimage(&self, current: &Self) -> bool {
        match (self, current) {
            (
                Self::Value {
                    meta: a,
                    value: left,
                },
                Self::Value {
                    meta: b,
                    value: right,
                },
            ) => a.class_name == b.class_name && left == right,
            (Self::MissingKey { parent: a }, Self::MissingKey { parent: b }) => {
                a.class_name == b.class_name
            }
            _ => self == current,
        }
    }
}

impl Registry {
    pub fn new(backend: Arc<dyn RegReadBackend>, current_user_sid: String) -> Self {
        Self {
            backend,
            resolver: PathResolver { current_user_sid },
        }
    }

    pub fn resolve(
        &self,
        input: TargetPath,
        view: RegView,
        config: &McpConfig,
    ) -> McpResult<CanonicalPath> {
        config.ensure_active()?;
        let path = match input {
            TargetPath::Canonical(path) => path,
            TargetPath::Display(text) => {
                let display = RegPath::parse(&text)?;
                if matches!(display.hive(), Hive::NativeNt | Hive::OfflineHive) {
                    return Err(McpError::Denied(
                        "Native NT and offline paths are disabled for MCP".into(),
                    ));
                }
                self.resolver.resolve_display(&text, view, |path| {
                    config
                        .check_read(path, false)
                        .map_err(|e| RegError::PolicyDenied(e.to_string()))?;
                    match self.backend.get_key_meta(path) {
                        Ok(_) => Ok(TargetStatus::Exists),
                        Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
                        Err(error) => Err(error),
                    }
                })?
            }
        };
        config.check_read(&path, false)?;
        Ok(path)
    }

    pub fn children(
        &self,
        path: &CanonicalPath,
        config: &McpConfig,
    ) -> McpResult<Vec<CanonicalKeyNode>> {
        config.check_read(path, false)?;
        let mut children = Vec::new();
        for child in self.backend.list_subkeys(path)? {
            match config.check_read(&child.path, false) {
                Ok(()) => children.push(child),
                Err(McpError::Denied(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(children)
    }

    pub fn values(&self, path: &CanonicalPath, config: &McpConfig) -> McpResult<Vec<VisibleValue>> {
        config.check_read(path, false)?;
        Ok(self
            .backend
            .list_values(path)?
            .iter()
            .map(visible_value)
            .collect())
    }

    pub fn value(
        &self,
        path: &CanonicalPath,
        name: &[u16],
        config: &McpConfig,
    ) -> McpResult<VisibleValue> {
        config.check_read(path, false)?;
        Ok(visible_value(&self.backend.read_value(path, name)?))
    }

    pub fn meta(&self, path: &CanonicalPath, config: &McpConfig) -> McpResult<KeyMeta> {
        config.check_read(path, false)?;
        Ok(self.backend.get_key_meta(path)?)
    }

    fn tree(
        &self,
        root: &CanonicalPath,
        config: &McpConfig,
        limit: usize,
    ) -> McpResult<Vec<TreeKey>> {
        config.check_read(root, true)?;
        let mut keys = Vec::new();
        let mut stack = vec![root.clone()];
        let mut bytes = 0;
        while let Some(path) = stack.pop() {
            if keys.len() == limit {
                return Err(McpError::Limit(format!("subtree exceeds {limit} keys")));
            }
            config.check_read(&path, false)?;
            let mut key = TreeKey {
                meta: self.backend.get_key_meta(&path)?,
                values: self.backend.list_values(&path)?,
                path,
            };
            key.values.sort_by_key(|value| name_identity(&value.name));
            let raw_size = key.path.subkey.len() * 2
                + key.meta.class_name.len() * 2
                + key
                    .values
                    .iter()
                    .map(|value| value.name.len() * 2 + value.data.raw_len())
                    .sum::<usize>();
            if raw_size > MAX_SNAPSHOT_BYTES - bytes {
                return Err(McpError::Limit("subtree exceeds 16 MiB".into()));
            }
            bytes += serde_json::to_vec(&key)?.len();
            if bytes > MAX_SNAPSHOT_BYTES {
                return Err(McpError::Limit("subtree exceeds 16 MiB".into()));
            }
            stack.extend(
                self.backend
                    .list_subkeys(&key.path)?
                    .into_iter()
                    .rev()
                    .map(|node| node.path),
            );
            if keys.len() + stack.len() + 1 > limit {
                return Err(McpError::Limit(format!("subtree exceeds {limit} keys")));
            }
            keys.push(key);
        }
        keys.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(keys)
    }

    pub fn snapshot(&self, root: CanonicalPath, config: &McpConfig) -> McpResult<Snapshot> {
        let keys = self
            .tree(&root, config, MAX_SNAPSHOT_KEYS)?
            .into_iter()
            .map(|key| SnapshotKey {
                path: key.path,
                meta: key.meta,
                values: key.values.iter().map(visible_value).collect(),
            })
            .collect();
        let snapshot = Snapshot { root, keys };
        if serde_json::to_vec(&snapshot)?.len() > MAX_SNAPSHOT_BYTES {
            return Err(McpError::Limit("serialized snapshot exceeds 16 MiB".into()));
        }
        Ok(snapshot)
    }

    pub fn before(&self, operation: &WriteOperation, config: &McpConfig) -> McpResult<Before> {
        let result = match operation {
            WriteOperation::SetValue { path, value } => {
                let meta = self.meta(path, config)?;
                let value = match self.backend.read_value(path, &value.name) {
                    Ok(value) => Some(value),
                    Err(RegError::NotFound(_)) => None,
                    Err(error) => return Err(error.into()),
                };
                Before::Value { meta, value }
            }
            WriteOperation::DeleteValue { path, name } => Before::Value {
                meta: self.meta(path, config)?,
                value: Some(self.backend.read_value(path, name)?),
            },
            WriteOperation::DeleteKey { path } => {
                Before::Tree(self.tree(path, config, MAX_DELETE_KEYS)?)
            }
            WriteOperation::CreateKey { path } => {
                match self.backend.get_key_meta(path) {
                    Ok(_) => return Err(RegError::Conflict("key already exists".into()).into()),
                    Err(RegError::NotFound(_)) => {}
                    Err(error) => return Err(error.into()),
                }
                let parent = path
                    .parent()
                    .ok_or_else(|| McpError::InvalidParams("cannot create a root".into()))?;
                Before::MissingKey {
                    parent: self.meta(&parent, config)?,
                }
            }
            WriteOperation::RenameKey { .. } => {
                return Err(McpError::Denied(
                    "rename is not an MCP proposal operation".into(),
                ));
            }
        };
        let link = match &result {
            Before::Value { value, .. } => value
                .as_ref()
                .is_some_and(|v| v.data.reg_type().code() == 6),
            Before::Tree(keys) => keys
                .iter()
                .flat_map(|k| &k.values)
                .any(|v| v.data.reg_type().code() == 6),
            Before::MissingKey { .. } => false,
        };
        if link {
            return Err(McpError::Denied("MCP cannot modify registry links".into()));
        }
        Ok(result)
    }
}

pub(crate) fn value_name(text: &str) -> McpResult<Vec<u16>> {
    let name = parse_escaped_utf16(text)?;
    if name.contains(&0) {
        return Err(McpError::InvalidParams(
            "value names cannot contain NUL".into(),
        ));
    }
    Ok(name)
}

pub(crate) fn sensitive_name(name: &[u16]) -> bool {
    let name = escape_utf16(name).to_ascii_lowercase();
    [
        "defaultpassword",
        "altdefaultpassword",
        "password",
        "passwd",
        "pwd",
        "密码",
        "secret",
        "token",
        "apikey",
        "api_key",
        "api-key",
    ]
    .iter()
    .any(|needle| name.contains(needle))
}

fn name_identity(name: &[u16]) -> CanonicalPath {
    CanonicalPath {
        root: regis_core::CanonicalRoot::Hklm,
        view: RegView::Bits64,
        subkey: name.to_vec(),
    }
}

fn visible_value(value: &RawValue) -> VisibleValue {
    VisibleValue {
        name: value.name.clone(),
        type_code: value.data.reg_type().code(),
        data: if sensitive_name(&value.name) {
            VisibleData::Hidden(REDACTED)
        } else {
            VisibleData::Bytes(value.data.to_raw())
        },
    }
}

pub(crate) fn diff(before: &Snapshot, after: &Snapshot) -> McpResult<serde_json::Value> {
    if before.root != after.root {
        return Err(McpError::InvalidParams(
            "diff snapshots must have the same canonical root and view".into(),
        ));
    }
    let left: BTreeMap<_, _> = before.keys.iter().map(|k| (&k.path, k)).collect();
    let right: BTreeMap<_, _> = after.keys.iter().map(|k| (&k.path, k)).collect();
    let mut changes = Vec::new();
    for (path, key) in &left {
        match right.get(path) {
            None => changes.push(serde_json::json!({"op": "delete_key", "path": path})),
            Some(other) if key.values != other.values => changes.push(serde_json::json!({"op": "values_changed", "path": path, "before": key.values, "after": other.values})),
            _ => {}
        }
    }
    for (path, key) in right {
        if !left.contains_key(path) {
            changes.push(serde_json::json!({"op": "create_key", "key": key}));
        }
    }
    Ok(serde_json::json!({"changes": changes, "redacted_values_compared": false}))
}
