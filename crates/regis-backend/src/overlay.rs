use crate::{
    CancellationToken, RegistryReader,
    capture::capture_read,
    util::{fold, now_filetime, parent, poisoned},
};
use regis_core::{
    CanonicalPath, RegBackend, RegError, RegReadBackend, RegResult,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    decoder::summarize_sddl,
    model::{AclSummary, KeyMeta, TargetStatus, UndoLossReport},
    pipeline::{WriteContext, WritePipeline},
    tx::{CapturedState, KeyImage, RawValue, WriteOperation},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, RwLock, TryLockError},
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MetadataChange {
    pub path: CanonicalPath,
    pub before: Option<KeyImage>,
    pub after: Option<KeyImage>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OverlayDiff {
    pub operations: Vec<WriteOperation>,
    pub metadata: Vec<MetadataChange>,
}

pub fn diff_states(before: &CapturedState, after: &CapturedState) -> RegResult<OverlayDiff> {
    let mut before = before.clone();
    before.normalize()?;
    let mut after = after.clone();
    after.normalize()?;
    if before.roots != after.roots {
        return Err(RegError::Conflict("diff scopes differ".into()));
    }
    if !before.losses.unreadable_subtrees.is_empty() || !after.losses.unreadable_subtrees.is_empty()
    {
        return Err(RegError::Unsupported(
            "cannot diff unreadable subtrees".into(),
        ));
    }
    let old: BTreeMap<_, _> = before.keys.iter().map(|k| (&k.path, k)).collect();
    let new: BTreeMap<_, _> = after.keys.iter().map(|k| (&k.path, k)).collect();
    let mut diff = OverlayDiff::default();
    let removed: Vec<_> = old
        .keys()
        .filter(|p| !new.contains_key(*p))
        .copied()
        .collect();
    for path in &removed {
        diff.metadata.push(MetadataChange {
            path: (*path).clone(),
            before: Some(old[path].clone()),
            after: None,
        });
        if !removed
            .iter()
            .any(|ancestor| ancestor != path && path.is_within(ancestor))
        {
            diff.operations.push(WriteOperation::DeleteKey {
                path: (*path).clone(),
            });
        }
    }
    for (path, key) in &new {
        if !old.contains_key(path) {
            diff.metadata.push(MetadataChange {
                path: (*path).clone(),
                before: None,
                after: Some((*key).clone()),
            });
            diff.operations.push(WriteOperation::CreateKey {
                path: (*path).clone(),
            });
            for value in &key.values {
                diff.operations.push(WriteOperation::SetValue {
                    path: (*path).clone(),
                    value: value.clone(),
                });
            }
        } else {
            let prior = old[path];
            let old_values: BTreeMap<_, _> =
                prior.values.iter().map(|v| (fold(&v.name), v)).collect();
            let new_values: BTreeMap<_, _> =
                key.values.iter().map(|v| (fold(&v.name), v)).collect();
            for (name, value) in &old_values {
                if !new_values.contains_key(name) {
                    diff.operations.push(WriteOperation::DeleteValue {
                        path: (*path).clone(),
                        name: value.name.clone(),
                    });
                }
            }
            for (name, value) in &new_values {
                if !old_values
                    .get(name)
                    .is_some_and(|v| v.data.same_bytes(&value.data))
                {
                    diff.operations.push(WriteOperation::SetValue {
                        path: (*path).clone(),
                        value: (*value).clone(),
                    });
                }
            }
            if prior.acl != key.acl || prior.class_name != key.class_name {
                diff.metadata.push(MetadataChange {
                    path: (*path).clone(),
                    before: Some(prior.clone()),
                    after: Some((*key).clone()),
                });
            }
        }
    }
    Ok(diff)
}

#[derive(Default)]
struct Layer {
    roots: Vec<CanonicalPath>,
    before: BTreeMap<CanonicalPath, KeyImage>,
    after: BTreeMap<CanonicalPath, KeyImage>,
    renames: Vec<(CanonicalPath, CanonicalPath)>,
    provisional_acl: BTreeSet<CanonicalPath>,
}
pub struct OverlayBackend {
    base: Arc<dyn RegistryReader>,
    layer: RwLock<Layer>,
    mutation: Mutex<()>,
    cancel: CancellationToken,
}
impl OverlayBackend {
    pub fn new(base: Arc<dyn RegistryReader>) -> Self {
        Self {
            base,
            layer: RwLock::new(Layer::default()),
            mutation: Mutex::new(()),
            cancel: CancellationToken::new(),
        }
    }
    pub fn with_cancellation(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }
    fn image(&self, path: &CanonicalPath) -> RegResult<Option<KeyImage>> {
        self.cancel.check()?;
        path.validate()?;
        let layer = self.layer.read().map_err(|_| poisoned("OverlayBackend"))?;
        if layer.roots.iter().any(|r| path.is_within(r)) {
            return layer
                .after
                .get(path)
                .cloned()
                .map(Some)
                .ok_or_else(|| RegError::NotFound(path.to_string()));
        }
        Ok(None)
    }
    fn cover(&self, path: &CanonicalPath) -> RegResult<()> {
        if self
            .layer
            .read()
            .map_err(|_| poisoned("OverlayBackend"))?
            .roots
            .iter()
            .any(|r| path.is_within(r))
        {
            return Ok(());
        }
        let baseline = capture_read(self.base.as_ref(), std::slice::from_ref(path), &self.cancel)?;
        let current = capture_read(self, std::slice::from_ref(path), &self.cancel)?;
        if !baseline.losses.is_empty() || !current.losses.is_empty() {
            return Err(RegError::Unsupported(
                "dry-run requires a complete readable baseline".into(),
            ));
        }
        let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
        let descendants: Vec<_> = layer
            .roots
            .iter()
            .filter(|p| p.is_within(path))
            .cloned()
            .collect();
        for image in baseline.keys {
            if !descendants.iter().any(|r| image.path.is_within(r)) {
                layer.before.insert(image.path.clone(), image);
            }
        }
        layer.after.retain(|p, _| !p.is_within(path));
        layer
            .after
            .extend(current.keys.into_iter().map(|k| (k.path.clone(), k)));
        layer.roots.retain(|p| !p.is_within(path));
        layer.roots.push(path.clone());
        Ok(())
    }
    fn states(&self) -> RegResult<(CapturedState, CapturedState)> {
        let layer = self.layer.read().map_err(|_| poisoned("OverlayBackend"))?;
        let make = |keys: &BTreeMap<CanonicalPath, KeyImage>| CapturedState {
            roots: layer.roots.clone(),
            keys: keys.values().cloned().collect(),
            losses: UndoLossReport::default(),
        };
        Ok((make(&layer.before), make(&layer.after)))
    }
    pub fn diff(&self) -> RegResult<OverlayDiff> {
        let (before, after) = self.states()?;
        self.plan(&before, &after)
    }

    // Apply only recorded rename intentions to a copy of the baseline. A raw
    // before/after comparison must never guess that a delete is a rename.
    fn plan(&self, before: &CapturedState, after: &CapturedState) -> RegResult<OverlayDiff> {
        let layer = self.layer.read().map_err(|_| poisoned("OverlayBackend"))?;
        let mut projected = before.clone();
        let mut operations = Vec::new();
        for (source, target) in &layer.renames {
            if !projected.keys.iter().any(|key| key.path == *source) {
                // A new key, not yet present on the base, needs only its final name.
                continue;
            }
            if projected.keys.iter().any(|key| key.path.is_within(target)) {
                return Err(RegError::Conflict(format!(
                    "rename target already exists: {target}"
                )));
            }
            for key in &mut projected.keys {
                if key.path.is_within(source) {
                    key.path.subkey =
                        [&target.subkey[..], &key.path.subkey[source.subkey.len()..]].concat();
                }
            }
            operations.push(WriteOperation::RenameKey {
                source: source.clone(),
                target: target.clone(),
            });
        }
        let mut diff = diff_states(&projected, after)?;
        operations.append(&mut diff.operations);
        diff.operations = operations;
        Ok(diff)
    }
    pub fn discard(&self) -> RegResult<()> {
        let _mutation = self.lock_mutation()?;
        *self.layer.write().map_err(|_| poisoned("OverlayBackend"))? = Layer::default();
        Ok(())
    }
    /// Each operation keeps its own pipeline confirmation and durable undo record.
    pub fn commit(
        &self,
        pipeline: &mut WritePipeline<'_>,
        context: impl Fn(&WriteOperation) -> RegResult<WriteContext>,
    ) -> RegResult<Vec<u64>> {
        if !pipeline.targets_backend(self.base.as_ref()) {
            return Err(RegError::Conflict(
                "dry-run commit requires a pipeline bound to its base backend".into(),
            ));
        }
        let _mutation = self.lock_mutation()?;
        let (mut before, after) = self.states()?;
        before.normalize()?;
        if before != capture_read(self.base.as_ref(), &before.roots, &self.cancel)? {
            return Err(RegError::Conflict("dry-run baseline changed".into()));
        }
        let diff = self.plan(&before, &after)?;
        for change in &diff.metadata {
            if let Some(key) = &change.after {
                let inherited = change.before.is_none()
                    && key.class_name.is_empty()
                    && self
                        .layer
                        .read()
                        .map_err(|_| poisoned("OverlayBackend"))?
                        .provisional_acl
                        .contains(&key.path);
                if !inherited {
                    return Err(RegError::Unsupported(
                        "WritePipeline cannot apply ACL/class changes".into(),
                    ));
                }
            }
        }
        let mut ids = Vec::new();
        for operation in diff.operations {
            self.cancel.check()?;
            let roots: Vec<_> = operation.paths().into_iter().cloned().collect();
            let expected = CapturedState {
                keys: before
                    .keys
                    .iter()
                    .filter(|key| roots.iter().any(|root| key.path.is_within(root)))
                    .cloned()
                    .collect(),
                roots,
                losses: UndoLossReport::default(),
            };
            let id = pipeline.execute_if_unchanged(
                operation.clone().into(),
                &context(&operation)?,
                &expected,
            )?;
            ids.push(id);
            let actual = &pipeline.history().get(id)?.after;
            let projected_acl = if let WriteOperation::CreateKey { path } = &operation {
                after
                    .keys
                    .iter()
                    .find(|key| key.path == *path)
                    .map(|key| (path, &key.acl))
            } else {
                None
            };
            if let WriteOperation::RenameKey { source, target } = &operation {
                let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
                if let Some(index) = layer
                    .renames
                    .iter()
                    .position(|(s, t)| s == source && t == target)
                {
                    layer.renames.remove(index);
                }
            }
            let after = actual;
            before
                .keys
                .retain(|key| !after.roots.iter().any(|root| key.path.is_within(root)));
            before.keys.extend(after.keys.iter().cloned());
            before.normalize()?;
            self.save_baseline(&before)?;
            let current = capture_read(self.base.as_ref(), &before.roots, &self.cancel)?;
            if matches!(
                operation,
                WriteOperation::CreateKey { .. }
                    | WriteOperation::DeleteKey { .. }
                    | WriteOperation::RenameKey { .. }
            ) {
                for parent in operation
                    .paths()
                    .into_iter()
                    .filter_map(CanonicalPath::parent)
                {
                    if let Some(expected) = before.keys.iter_mut().find(|key| key.path == parent)
                        && let Some(actual) = current.keys.iter().find(|key| key.path == parent)
                    {
                        expected.last_write_time = actual.last_write_time;
                    }
                }
                self.save_baseline(&before)?;
            }
            if let Some((path, predicted)) = projected_acl {
                let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
                layer.provisional_acl.remove(path);
                if after
                    .keys
                    .iter()
                    .find(|key| key.path == *path)
                    .map(|key| &key.acl)
                    != Some(predicted)
                {
                    return Err(RegError::Conflict(format!(
                        "Created {path} (journal #{id}), but its actual ACL differs from the rehearsal estimate. Remaining changes stopped; review history before continuing."
                    )));
                }
            }
            if before != current {
                return Err(RegError::Conflict(
                    "dry-run baseline changed during commit".into(),
                ));
            }
        }
        *self.layer.write().map_err(|_| poisoned("OverlayBackend"))? = Layer::default();
        Ok(ids)
    }
    fn lock_mutation(&self) -> RegResult<MutexGuard<'_, ()>> {
        self.mutation.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => {
                RegError::Conflict("dry-run mutation already in progress".into())
            }
            TryLockError::Poisoned(_) => poisoned("OverlayBackend"),
        })
    }

    fn save_baseline(&self, state: &CapturedState) -> RegResult<()> {
        self.layer
            .write()
            .map_err(|_| poisoned("OverlayBackend"))?
            .before = state
            .keys
            .iter()
            .cloned()
            .map(|key| (key.path.clone(), key))
            .collect();
        Ok(())
    }

    fn modify(
        &self,
        path: &CanonicalPath,
        change: impl FnOnce(&mut KeyImage) -> RegResult<()>,
    ) -> RegResult<()> {
        let _mutation = self.lock_mutation()?;
        self.cover(path)?;
        let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
        let key = layer
            .after
            .get_mut(path)
            .ok_or_else(|| RegError::NotFound(path.to_string()))?;
        change(key)?;
        key.last_write_time = Some(now_filetime());
        Ok(())
    }
}
impl RegistryReader for OverlayBackend {
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        match self.image(path)? {
            Some(k) => Ok(crate::traversal::is_link(&k.values)),
            None => self.base.is_link(path),
        }
    }
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        cancel.check()?;
        let image = self.image(path)?;
        let mut paths = BTreeSet::new();
        if image.is_none() {
            for name in self.base.subkey_names(path, cancel)? {
                let child = path.join(&name)?;
                paths.replace(child);
            }
        }
        {
            let layer = self.layer.read().map_err(|_| poisoned("OverlayBackend"))?;
            paths.retain(|p| !layer.roots.iter().any(|r| p.is_within(r)));
            for p in layer
                .after
                .keys()
                .filter(|p| p.parent().as_ref() == Some(path))
            {
                paths.replace(p.clone());
            }
        }
        Ok(paths
            .into_iter()
            .map(|p| crate::util::leaf(&p).to_vec())
            .collect())
    }
}
impl RegReadBackend for OverlayBackend {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.subkey_names(path, &self.cancel)?
            .iter()
            .map(|name| {
                let path = path.join(name)?;
                let meta = self.get_key_meta(&path)?;
                Ok(CanonicalKeyNode { path, meta })
            })
            .collect()
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        match self.image(path)? {
            Some(k) => Ok(k.values),
            None => self.base.list_values(path),
        }
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        match self.image(path)? {
            None => {
                let mut meta = self.base.get_key_meta(path)?;
                meta.subkey_count = self.subkey_names(path, &self.cancel)?.len() as u32;
                Ok(meta)
            }
            Some(k) => {
                let layer = self.layer.read().map_err(|_| poisoned("OverlayBackend"))?;
                Ok(KeyMeta {
                    subkey_count: layer
                        .after
                        .keys()
                        .filter(|p| p.parent().as_ref() == Some(path))
                        .count() as u32,
                    value_count: k.values.len() as u32,
                    last_write_filetime: k.last_write_time.ok_or_else(|| {
                        RegError::Unsupported("overlay key has no timestamp".into())
                    })?,
                    class_name: k.class_name,
                })
            }
        }
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        self.list_values(path)?
            .into_iter()
            .find(|v| fold(&v.name) == fold(name))
            .ok_or_else(|| RegError::NotFound(format!("value at {path}")))
    }
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        match self.image(path)? {
            None => self.base.read_acl(path),
            Some(k) => {
                let bytes = k
                    .acl
                    .ok_or_else(|| RegError::Unsupported("overlay image has no ACL".into()))?;
                let sddl =
                    String::from_utf8(bytes).map_err(|e| RegError::Unsupported(e.to_string()))?;
                Ok(AclSummary {
                    summary: if self
                        .layer
                        .read()
                        .map_err(|_| poisoned("OverlayBackend"))?
                        .provisional_acl
                        .contains(path)
                    {
                        let mut summary = summarize_sddl(&sddl)?;
                        summary.insert(0, "演练：继承权限待实际创建确认".into());
                        summary
                    } else {
                        summarize_sddl(&sddl)?
                    },
                    sddl,
                })
            }
        }
    }
}
impl RegBackend for OverlayBackend {
    fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
        match self.get_key_meta(p) {
            Ok(_) => Ok(TargetStatus::Exists),
            Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
            Err(e) => Err(e),
        }
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        capture_read(self, roots, &self.cancel)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        RestoreCapabilities {
            acl: true,
            last_write_time: true,
        }
    }
    fn set_value(&self, p: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        self.modify(p, |k| {
            k.values.retain(|v| fold(&v.name) != fold(&value.name));
            k.values.push(value.clone());
            Ok(())
        })
    }
    fn delete_value(&self, p: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        self.modify(p, |k| {
            let index = k
                .values
                .iter()
                .position(|v| fold(&v.name) == fold(name))
                .ok_or_else(|| RegError::NotFound(format!("value at {p}")))?;
            k.values.remove(index);
            Ok(())
        })
    }
    fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
        let _mutation = self.lock_mutation()?;
        let parent = parent(p)?;
        let acl = self.read_acl(&parent)?;
        self.cover(p)?;
        let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
        if layer.after.contains_key(p) {
            return Err(RegError::Conflict(p.to_string()));
        }
        layer.provisional_acl.insert(p.clone());
        layer.after.insert(
            p.clone(),
            KeyImage {
                path: p.clone(),
                values: vec![],
                acl: Some(acl.sddl.into_bytes()),
                last_write_time: Some(now_filetime()),
                class_name: vec![],
            },
        );
        Ok(())
    }
    fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
        parent(p)?;
        let _mutation = self.lock_mutation()?;
        self.cover(p)?;
        let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
        if !layer.after.contains_key(p) {
            return Err(RegError::NotFound(p.to_string()));
        }
        layer.after.retain(|path, _| !path.is_within(p));
        layer.provisional_acl.retain(|path| !path.is_within(p));
        Ok(())
    }
    fn rename_key(&self, source: &CanonicalPath, target: &CanonicalPath) -> RegResult<()> {
        WriteOperation::RenameKey {
            source: source.clone(),
            target: target.clone(),
        }
        .validate()?;
        let _mutation = self.lock_mutation()?;
        self.cover(source)?;
        self.cover(target)?;
        let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
        if !layer.after.contains_key(source) {
            return Err(RegError::NotFound(source.to_string()));
        }
        if layer.after.contains_key(target) {
            return Err(RegError::Conflict(target.to_string()));
        }
        let moved: Vec<_> = layer
            .after
            .extract_if(.., |p, _| p.is_within(source))
            .map(|(_, key)| key)
            .collect();
        layer.renames.push((source.clone(), target.clone()));
        for mut key in moved {
            let provisional = layer.provisional_acl.remove(&key.path);
            key.path = CanonicalPath {
                root: target.root.clone(),
                view: target.view,
                subkey: [&target.subkey[..], &key.path.subkey[source.subkey.len()..]].concat(),
            };
            if provisional {
                layer.provisional_acl.insert(key.path.clone());
            }
            layer.after.insert(key.path.clone(), key);
        }
        Ok(())
    }
    fn restore(&self, state: &CapturedState) -> RegResult<()> {
        let mut state = state.clone();
        state.normalize()?;
        if !state.losses.is_empty()
            || state
                .keys
                .iter()
                .any(|k| k.acl.is_none() || k.last_write_time.is_none())
        {
            return Err(RegError::Unsupported(
                "overlay restore requires complete metadata".into(),
            ));
        }
        let _mutation = self.lock_mutation()?;
        for key in &state.keys {
            if let Some(parent) = key.path.parent()
                && !state.keys.iter().any(|k| k.path == parent)
            {
                self.get_key_meta(&parent)?;
            }
        }
        for root in &state.roots {
            self.cover(root)?;
        }
        let mut layer = self.layer.write().map_err(|_| poisoned("OverlayBackend"))?;
        // Undo/restore may replace both sides of a pending rename.
        layer.renames.retain(|(source, target)| {
            !state
                .roots
                .iter()
                .any(|root| source.is_within(root) || target.is_within(root))
        });
        layer
            .provisional_acl
            .retain(|p| !state.roots.iter().any(|root| p.is_within(root)));
        layer
            .after
            .retain(|p, _| !state.roots.iter().any(|r| p.is_within(r)));
        layer
            .after
            .extend(state.keys.into_iter().map(|k| (k.path.clone(), k)));
        Ok(())
    }
}
