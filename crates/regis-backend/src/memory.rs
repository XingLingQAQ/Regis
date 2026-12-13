use crate::{
    CancellationToken,
    util::{fold, leaf, now_filetime, parent, poisoned},
};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegReadBackend, RegResult, RegView,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    decoder::summarize_sddl,
    model::{AclSummary, KeyMeta, TargetStatus, UndoLossReport},
    tx::{CapturedState, KeyImage, RawValue, WriteOperation},
};
use std::{
    collections::BTreeMap,
    sync::{RwLock, RwLockReadGuard, RwLockWriteGuard},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyFlags {
    pub volatile: bool,
    pub symbolic_link: bool,
}

#[derive(Debug, Clone)]
struct Key {
    values: BTreeMap<Vec<u16>, RawValue>,
    acl: AclSummary,
    time: u64,
    class: Vec<u16>,
    flags: KeyFlags,
}

impl Key {
    fn new(acl: AclSummary, flags: KeyFlags) -> Self {
        Self {
            values: BTreeMap::new(),
            acl,
            time: now_filetime(),
            class: vec![],
            flags,
        }
    }
}

type Keys = BTreeMap<CanonicalPath, Key>;

/// ACLs are stored metadata; host token access checks are not simulated.
#[derive(Debug)]
pub struct MemoryBackend {
    keys: RwLock<Keys>,
    root_acl: AclSummary,
    cancel: CancellationToken,
}

impl Default for MemoryBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryBackend {
    pub fn new() -> Self {
        Self::with_root_acl("O:SYG:SYD:(A;;KA;;;WD)").expect("constant SDDL")
    }
    pub fn with_root_acl(sddl: &str) -> RegResult<Self> {
        let acl = AclSummary {
            sddl: sddl.into(),
            summary: summarize_sddl(sddl)?,
        };
        let mut keys = BTreeMap::new();
        for view in [RegView::Bits32, RegView::Bits64] {
            keys.insert(
                CanonicalPath::new(CanonicalRoot::Hklm, view, vec![])?,
                Key::new(acl.clone(), KeyFlags::default()),
            );
        }
        Ok(Self {
            keys: RwLock::new(keys),
            root_acl: acl,
            cancel: CancellationToken::new(),
        })
    }
    pub fn with_cancellation(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }
    pub fn mount_root(&self, root: CanonicalRoot) -> RegResult<()> {
        let mut keys = self.write()?;
        for view in [RegView::Bits32, RegView::Bits64] {
            let path = CanonicalPath::new(root.clone(), view, vec![])?;
            keys.entry(path)
                .or_insert_with(|| Key::new(self.root_acl.clone(), KeyFlags::default()));
        }
        Ok(())
    }
    pub fn create_key_with_flags(&self, path: &CanonicalPath, flags: KeyFlags) -> RegResult<()> {
        self.cancel.check()?;
        let parent = parent(path)?;
        let mut keys = self.write()?;
        let parent_key = get(&keys, &parent)?;
        if parent_key.flags.symbolic_link {
            return Err(RegError::Unsupported(
                "cannot create children of a link".into(),
            ));
        }
        let acl = parent_key.acl.clone();
        if keys.contains_key(path) {
            return Err(RegError::Conflict(path.to_string()));
        }
        keys.insert(path.clone(), Key::new(acl, flags));
        get_mut(&mut keys, &parent)?.time = now_filetime();
        Ok(())
    }
    pub fn key_flags(&self, path: &CanonicalPath) -> RegResult<KeyFlags> {
        Ok(get(&*self.read()?, path)?.flags)
    }
    pub fn set_acl(&self, path: &CanonicalPath, sddl: &str) -> RegResult<()> {
        let acl = AclSummary {
            sddl: sddl.into(),
            summary: summarize_sddl(sddl)?,
        };
        let mut keys = self.write()?;
        let key = get_mut(&mut keys, path)?;
        key.acl = acl;
        key.time = now_filetime();
        Ok(())
    }
    pub fn list_subkey_names(&self, path: &CanonicalPath) -> RegResult<Vec<Vec<u16>>> {
        self.cancel.check()?;
        let keys = self.read()?;
        get(&keys, path)?;
        keys.keys()
            .filter(|p| p.parent().as_ref() == Some(path))
            .map(|p| {
                self.cancel.check()?;
                Ok(leaf(p).to_vec())
            })
            .collect()
    }
    fn read(&self) -> RegResult<RwLockReadGuard<'_, Keys>> {
        self.cancel.check()?;
        self.keys.read().map_err(|_| poisoned("MemoryBackend"))
    }
    fn write(&self) -> RegResult<RwLockWriteGuard<'_, Keys>> {
        self.cancel.check()?;
        self.keys.write().map_err(|_| poisoned("MemoryBackend"))
    }
}

fn get<'a>(keys: &'a Keys, path: &CanonicalPath) -> RegResult<&'a Key> {
    path.validate()?;
    keys.get(path)
        .ok_or_else(|| RegError::NotFound(path.to_string()))
}
fn get_mut<'a>(keys: &'a mut Keys, path: &CanonicalPath) -> RegResult<&'a mut Key> {
    path.validate()?;
    keys.get_mut(path)
        .ok_or_else(|| RegError::NotFound(path.to_string()))
}

impl RegReadBackend for MemoryBackend {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.list_subkey_names(path)?
            .into_iter()
            .map(|name| {
                self.cancel.check()?;
                let path = path.join(&name)?;
                let meta = self.get_key_meta(&path)?;
                Ok(CanonicalKeyNode { path, meta })
            })
            .collect()
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        self.cancel.check()?;
        get(&*self.read()?, path)?
            .values
            .values()
            .map(|v| {
                self.cancel.check()?;
                Ok(v.clone())
            })
            .collect()
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        self.cancel.check()?;
        let keys = self.read()?;
        let key = get(&keys, path)?;
        Ok(KeyMeta {
            subkey_count: keys
                .keys()
                .filter(|p| p.parent().as_ref() == Some(path))
                .count()
                .try_into()
                .expect("memory key count"),
            value_count: key.values.len().try_into().expect("memory value count"),
            last_write_filetime: key.time,
            class_name: key.class.clone(),
        })
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        self.cancel.check()?;
        get(&*self.read()?, path)?
            .values
            .get(&fold(name))
            .cloned()
            .ok_or_else(|| RegError::NotFound(format!("value at {path}")))
    }
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        Ok(get(&*self.read()?, path)?.acl.clone())
    }
}

impl RegBackend for MemoryBackend {
    fn target_status(&self, path: &CanonicalPath) -> RegResult<TargetStatus> {
        self.cancel.check()?;
        path.validate()?;
        Ok(if self.read()?.contains_key(path) {
            TargetStatus::Exists
        } else {
            TargetStatus::Missing
        })
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        self.cancel.check()?;
        let keys = self.read()?;
        let mut state = CapturedState {
            roots: roots.to_vec(),
            keys: vec![],
            losses: UndoLossReport::default(),
        };
        state.normalize()?;
        for (path, key) in keys
            .iter()
            .filter(|(p, _)| roots.iter().any(|r| p.is_within(r)))
        {
            self.cancel.check()?;
            if key.flags != KeyFlags::default() {
                return Err(RegError::Unsupported(format!(
                    "core KeyImage cannot preserve volatile/link flags: {path}"
                )));
            }
            state.keys.push(KeyImage {
                path: path.clone(),
                values: key.values.values().cloned().collect(),
                acl: Some(key.acl.sddl.as_bytes().to_vec()),
                last_write_time: Some(key.time),
                class_name: key.class.clone(),
            });
        }
        state.normalize()?;
        Ok(state)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        RestoreCapabilities {
            acl: true,
            last_write_time: true,
        }
    }
    fn set_value(&self, path: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        let mut keys = self.write()?;
        let key = get_mut(&mut keys, path)?;
        key.values.insert(fold(&value.name), value.clone());
        key.time = now_filetime();
        Ok(())
    }
    fn delete_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        let mut keys = self.write()?;
        let key = get_mut(&mut keys, path)?;
        key.values
            .remove(&fold(name))
            .ok_or_else(|| RegError::NotFound(format!("value at {path}")))?;
        key.time = now_filetime();
        Ok(())
    }
    fn create_key(&self, path: &CanonicalPath) -> RegResult<()> {
        self.create_key_with_flags(path, KeyFlags::default())
    }
    fn delete_key_tree(&self, path: &CanonicalPath) -> RegResult<()> {
        let parent = parent(path)?;
        let mut keys = self.write()?;
        get(&keys, path)?;
        let remove: Vec<_> = keys.keys().filter(|p| p.is_within(path)).cloned().collect();
        for key in remove {
            self.cancel.check()?;
            keys.remove(&key);
        }
        get_mut(&mut keys, &parent)?.time = now_filetime();
        Ok(())
    }
    fn rename_key(&self, source: &CanonicalPath, target: &CanonicalPath) -> RegResult<()> {
        WriteOperation::RenameKey {
            source: source.clone(),
            target: target.clone(),
        }
        .validate()?;
        let mut keys = self.write()?;
        get(&keys, source)?;
        if keys.contains_key(target) {
            return Err(RegError::Conflict(target.to_string()));
        }
        let moved: Vec<_> = keys
            .keys()
            .filter(|p| p.is_within(source))
            .cloned()
            .collect();
        self.cancel.check()?;
        for path in moved {
            let key = keys.remove(&path).expect("collected key under write lock");
            let subkey = [&target.subkey[..], &path.subkey[source.subkey.len()..]].concat();
            keys.insert(
                CanonicalPath {
                    root: target.root.clone(),
                    view: target.view,
                    subkey,
                },
                key,
            );
        }
        get_mut(&mut keys, &parent(source)?)?.time = now_filetime();
        Ok(())
    }
    fn restore(&self, state: &CapturedState) -> RegResult<()> {
        let mut state = state.clone();
        state.normalize()?;
        if !state.losses.unreadable_subtrees.is_empty() {
            return Err(RegError::Unsupported(
                "cannot restore an incomplete image".into(),
            ));
        }
        let mut keys = self.write()?;
        let mut replacement = keys.clone();
        replacement.retain(|p, _| !state.roots.iter().any(|r| p.is_within(r)));
        for image in state.keys {
            self.cancel.check()?;
            let acl = match image.acl {
                Some(bytes) => {
                    let sddl = String::from_utf8(bytes)
                        .map_err(|e| RegError::Unsupported(e.to_string()))?;
                    AclSummary {
                        summary: summarize_sddl(&sddl)?,
                        sddl,
                    }
                }
                None => match image.path.parent() {
                    Some(parent) => get(&replacement, &parent)?.acl.clone(),
                    None => self.root_acl.clone(),
                },
            };
            if let Some(parent) = image.path.parent() {
                get(&replacement, &parent)?;
            }
            replacement.insert(
                image.path,
                Key {
                    values: image
                        .values
                        .into_iter()
                        .map(|v| (fold(&v.name), v))
                        .collect(),
                    acl,
                    time: image.last_write_time.unwrap_or_else(now_filetime),
                    class: image.class_name,
                    flags: KeyFlags::default(),
                },
            );
        }
        *keys = replacement;
        Ok(())
    }
}
