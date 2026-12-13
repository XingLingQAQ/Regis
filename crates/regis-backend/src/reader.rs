use crate::CancellationToken;
use regis_core::{CanonicalPath, RegReadBackend, RegResult};

/// Name enumeration does not open children or fetch their metadata.
pub trait RegistryReader: RegReadBackend {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>>;
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool>;
}

impl RegistryReader for crate::MemoryBackend {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        cancel.check()?;
        self.list_subkey_names(path)
    }
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        Ok(self.key_flags(path)?.symbolic_link
            || crate::traversal::is_link(&self.list_values(path)?))
    }
}
impl RegistryReader for crate::OfflineHiveBackend {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        cancel.check()?;
        self.list_subkey_names(path)
    }
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        self.is_symbolic_link(path)
    }
}
#[cfg(windows)]
impl RegistryReader for crate::Win32Backend {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        self.cancel.check()?;
        self.clone()
            .with_cancellation(cancel.clone())
            .list_subkey_names(path)
    }
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        self.is_symbolic_link(path)
    }
}
#[cfg(windows)]
impl RegistryReader for crate::NativeNtBackend {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        let root = crate::native_nt::NativePath::from_canonical(path)?;
        let names = self
            .clone()
            .with_cancellation(cancel.clone())
            .with_view(path.view)
            .list_subkeys_raw(&root)?;
        Ok(names
            .into_iter()
            .map(|node| node.path.as_utf16()[root.as_utf16().len() + 1..].to_vec())
            .collect())
    }
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        Ok(crate::traversal::is_link(&self.list_values(path)?))
    }
}
#[cfg(windows)]
impl RegistryReader for crate::RemoteBackend {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        self.subkey_names_cancellable(path, cancel)
    }
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        Ok(crate::traversal::is_link(&self.list_values(path)?))
    }
}
