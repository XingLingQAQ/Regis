use regis_backend::{CancellationToken, RegistryReader};
use regis_core::{
    CanonicalPath, CanonicalRoot, Hive, RegError, RegPath, RegResult, RegValue, RegView,
    RemoteRoot,
    model::{AclSummary, KeyMeta, KeyNode, TargetStatus},
    path::{PathResolver, escape_utf16, parse_escaped_utf16},
    snapshot::KeySnapshot,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct DisplayReader {
    pub raw: Arc<dyn RegistryReader>,
    pub sid: String,
    pub view: RegView,
    pub remote: Option<(String, String)>,
    #[cfg(windows)]
    pub native: Option<Arc<regis_backend::NativeNtBackend>>,
}

impl DisplayReader {
    pub fn new(raw: Arc<dyn RegistryReader>, sid: String) -> Self {
        Self {
            raw,
            sid,
            view: RegView::Bits64,
            remote: None,
            #[cfg(windows)]
            native: None,
        }
    }

    pub(crate) fn sync_view(&mut self, view: RegView) {
        self.view = view;
        #[cfg(windows)]
        if let Some(native) = self.native.as_ref() {
            let reader = Arc::new(native.as_ref().clone().with_view(view));
            self.raw = reader.clone();
            self.native = Some(reader);
        }
    }
    pub fn resolve(&self, path: &RegPath) -> RegResult<CanonicalPath> {
        self.check_remote_hive(path)?;
        if path.hive() == Hive::NativeNt {
            #[cfg(windows)]
            if self.native.is_none() {
                return Err(RegError::Unsupported("Native NT is read-only".into()));
            }
            #[cfg(not(windows))]
            return Err(RegError::Unsupported("Native NT requires Windows".into()));
        }
        let resolver = PathResolver {
            current_user_sid: self.sid.clone(),
        };
        let mut canonical = resolver.resolve_display(&path.to_string(), self.view, |p| {
            let p = self.remote_path(p.clone());
            match self.raw.get_key_meta(&p) {
                Ok(_) => Ok(TargetStatus::Exists),
                Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
                Err(error) => Err(error),
            }
        })?;
        canonical = self.remote_path(canonical);
        Ok(canonical)
    }

    pub fn diagnostic_roots(
        &self,
        current: &RegPath,
        global: bool,
    ) -> RegResult<Vec<CanonicalPath>> {
        let current = self.resolve(current)?;
        if !global {
            return Ok(vec![current]);
        }
        if matches!(current.root, CanonicalRoot::OfflineHive(_)) {
            return Ok(vec![CanonicalPath {
                subkey: vec![],
                ..current
            }]);
        }
        if self.remote.is_some() {
            let mut roots = vec![self.resolve(&RegPath::root(Hive::Hklm))?];
            if let CanonicalRoot::Remote {
                root: RemoteRoot::Hku(_),
                ..
            } = current.root
            {
                roots.push(CanonicalPath {
                    subkey: vec![],
                    ..current
                });
            }
            return Ok(roots);
        }
        [Hive::Hklm, Hive::Hkcu]
            .into_iter()
            .map(|hive| self.resolve(&RegPath::root(hive)))
            .collect()
    }

    fn check_remote_hive(&self, path: &RegPath) -> RegResult<()> {
        if self.remote.is_some() && !matches!(path.hive(), Hive::Hklm | Hive::Hku) {
            return Err(RegError::Unsupported(
                "远程目标必须使用 HKLM 或显式 HKU 用户 SID，不能沿用本地用户。".into(),
            ));
        }
        Ok(())
    }

    pub fn resolve_legacy(&self, path: &RegPath) -> RegResult<CanonicalPath> {
        self.check_remote_hive(path)?;
        let resolver = PathResolver {
            current_user_sid: self.sid.clone(),
        };
        let canonical = resolver.resolve(path, self.view, |p| {
            match self.raw.get_key_meta(&self.remote_path(p.clone())) {
                Ok(_) => Ok(TargetStatus::Exists),
                Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
                Err(error) => Err(error),
            }
        })?;
        Ok(self.remote_path(canonical))
    }

    fn remote_path(&self, mut path: CanonicalPath) -> CanonicalPath {
        if let Some((machine, machine_guid)) = &self.remote {
            let root = match path.root {
                CanonicalRoot::Hklm => RemoteRoot::Hklm,
                CanonicalRoot::Hku(sid) => RemoteRoot::Hku(sid),
                _ => return path,
            };
            path.root = CanonicalRoot::Remote {
                machine: machine.clone(),
                machine_guid: machine_guid.clone(),
                root,
            };
        }
        path
    }

    pub fn display(&self, path: &CanonicalPath) -> RegResult<RegPath> {
        let root = match &path.root {
            CanonicalRoot::Hklm
            | CanonicalRoot::Remote {
                root: RemoteRoot::Hklm,
                ..
            } => "HKLM".into(),
            CanonicalRoot::Hku(sid)
            | CanonicalRoot::Remote {
                root: RemoteRoot::Hku(sid),
                ..
            } => format!("HKU\\{sid}"),
            CanonicalRoot::OfflineHive(id) => format!("OFFLINE\\{id}"),
        };
        RegPath::parse(&format!("{root}\\{}", escape_utf16(&path.subkey)))
    }

    pub fn list_values(&self, path: &RegPath) -> RegResult<Vec<RegValue>> {
        #[cfg(windows)]
        if let Some(native) = &self.native {
            return Ok(native
                .list_values_raw(&native_path(path)?)?
                .into_iter()
                .map(display_value)
                .collect());
        }
        Ok(self
            .raw
            .list_values(&self.resolve(path)?)?
            .into_iter()
            .map(display_value)
            .collect())
    }

    pub fn read_value(&self, path: &RegPath, name: &str) -> RegResult<RegValue> {
        #[cfg(windows)]
        if let Some(native) = &self.native {
            return Ok(display_value(native.read_value_raw(
                &native_path(path)?,
                &parse_escaped_utf16(name)?,
            )?));
        }
        Ok(display_value(self.raw.read_value(
            &self.resolve(path)?,
            &parse_escaped_utf16(name)?,
        )?))
    }

    pub fn get_key_meta(&self, path: &RegPath) -> RegResult<KeyMeta> {
        #[cfg(windows)]
        if let Some(native) = &self.native {
            return native.get_key_meta_raw(&native_path(path)?);
        }
        let mut meta = self.raw.get_key_meta(&self.resolve(path)?)?;
        if path.hive() == Hive::Hkcr && path.subkey().is_empty() && meta.subkey_count == 0 {
            let machine = self.resolve(&RegPath::new(Hive::Hklm, r"Software\Classes")?)?;
            if let Ok(machine_meta) = self.raw.get_key_meta(&machine)
                && machine_meta.subkey_count > 0
            {
                meta.subkey_count = machine_meta.subkey_count;
            }
        }
        Ok(meta)
    }

    pub fn read_acl(&self, path: &RegPath) -> RegResult<AclSummary> {
        #[cfg(windows)]
        if let Some(native) = &self.native {
            return native.read_acl_raw(&native_path(path)?);
        }
        self.raw.read_acl(&self.resolve(path)?)
    }

    pub fn list_subkeys(&self, path: &RegPath) -> RegResult<Vec<KeyNode>> {
        #[cfg(windows)]
        if let Some(native) = &self.native {
            return native
                .list_subkeys_raw(&native_path(path)?)?
                .into_iter()
                .map(|n| {
                    Ok(KeyNode {
                        path: RegPath::new(Hive::NativeNt, escape_utf16(&n.path.as_utf16()[10..]))?,
                        meta: native.get_key_meta_raw(&n.path)?,
                    })
                })
                .collect();
        }
        // The HKCR root exposes the direct children of both Classes roots.
        // Do not recursively union duplicate classes or merge their writable
        // values. resolve() still selects one concrete owner for each key.
        if path.hive() == Hive::Hkcr && path.subkey().is_empty() {
            self.check_remote_hive(path)?;
            let mut children = std::collections::BTreeMap::new();
            let mut available = false;
            for hive in [Hive::Hkcu, Hive::Hklm] {
                let source = self.resolve(&RegPath::new(hive, r"Software\Classes")?)?;
                let nodes = match self.raw.list_subkeys(&source) {
                    Ok(nodes) => {
                        available = true;
                        nodes
                    }
                    Err(RegError::NotFound(_)) => continue,
                    Err(e) => return Err(e),
                };
                for node in nodes {
                    let name = node
                        .path
                        .subkey
                        .get(source.subkey.len() + 1..)
                        .ok_or_else(|| RegError::InvalidPath(node.path.to_string()))?;
                    let display = path.join(&escape_utf16(name))?;
                    // CanonicalPath comparison applies the same registry
                    // case-folding as resolution, with a common comparison root.
                    let identity =
                        CanonicalPath::new(CanonicalRoot::Hklm, self.view, name.to_vec())?;
                    children.entry(identity).or_insert(KeyNode {
                        path: display,
                        meta: node.meta,
                    });
                }
            }
            if !available {
                return Err(RegError::NotFound(path.to_string()));
            }
            return Ok(children.into_values().collect());
        }
        let root = self.resolve(path)?;
        self.raw
            .list_subkeys(&root)?
            .into_iter()
            .map(|n| {
                let name =
                    &n.path.subkey[root.subkey.len() + usize::from(!root.subkey.is_empty())..];
                Ok(KeyNode {
                    path: path.join(&escape_utf16(name))?,
                    meta: n.meta,
                })
            })
            .collect()
    }

    pub fn snapshot_subtree(&self, path: &RegPath) -> RegResult<KeySnapshot> {
        if path.hive() == Hive::NativeNt {
            return Err(RegError::Unsupported(
                "Export Native NT names with the raw reader".into(),
            ));
        }
        fn build(
            reader: &DisplayReader,
            path: &RegPath,
            cancel: &CancellationToken,
        ) -> RegResult<KeySnapshot> {
            cancel.check()?;
            let canonical = reader.resolve(path)?;
            if reader.raw.is_link(&canonical)? {
                return Err(RegError::Unsupported(
                    "Registry links are not followed".into(),
                ));
            }
            let values = reader
                .raw
                .list_values(&canonical)?
                .into_iter()
                .map(|v| {
                    let name = String::from_utf16(&v.name).map_err(|_| {
                        RegError::Unsupported(
                            "Use a JSON snapshot for unpaired UTF-16 names".into(),
                        )
                    })?;
                    Ok(RegValue::new(name, v.data))
                })
                .collect::<RegResult<Vec<_>>>()?;
            let children = reader
                .list_subkeys(path)?
                .into_iter()
                .map(|node| build(reader, &node.path, cancel))
                .collect::<RegResult<_>>()?;
            let units = parse_escaped_utf16(path.subkey())?;
            let subkey = String::from_utf16(&units).map_err(|_| {
                RegError::Unsupported("Use a JSON snapshot for unpaired UTF-16 paths".into())
            })?;
            KeySnapshot::new(RegPath::new(path.hive(), subkey)?, values, children)
        }
        build(self, path, &CancellationToken::new())
    }
}

#[cfg(windows)]
fn native_path(path: &RegPath) -> RegResult<regis_backend::native_nt::NativePath> {
    regis_backend::native_nt::NativePath::new(parse_escaped_utf16(&path.to_string())?)
}

pub fn display_value(value: regis_core::tx::RawValue) -> RegValue {
    RegValue::new(escape_utf16(&value.name), value.data)
}
