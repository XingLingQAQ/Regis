use crate::{
    CancellationToken, RegistryReader,
    traversal::{self, SkippedScanEntry},
    util::poisoned,
};
use regis_core::{CanonicalPath, RegResult};
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloatEntry {
    pub path: CanonicalPath,
    pub value_bytes: u64,
    pub subtree_bytes: u64,
    pub value_count: u64,
    pub subkey_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloatScanReport {
    pub entries: Vec<BloatEntry>,
    pub skipped_count: usize,
    pub skipped_errors: Vec<SkippedScanEntry>,
}

pub struct BloatAnalyzer<'a> {
    backend: &'a dyn RegistryReader,
}
impl<'a> BloatAnalyzer<'a> {
    pub fn new(backend: &'a dyn RegistryReader) -> Self {
        Self { backend }
    }
    pub fn analyze(
        &self,
        root: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<BloatEntry>> {
        self.analyze_with_progress(root, cancel, &|| {})
    }

    pub fn analyze_with_progress(
        &self,
        root: &CanonicalPath,
        cancel: &CancellationToken,
        progress: &(impl Fn() + Sync),
    ) -> RegResult<Vec<BloatEntry>> {
        self.analyze_roots(std::slice::from_ref(root), cancel, &|_| progress())
    }

    pub fn analyze_roots(
        &self,
        roots: &[CanonicalPath],
        cancel: &CancellationToken,
        progress: &(impl Fn(&CanonicalPath) + Sync),
    ) -> RegResult<Vec<BloatEntry>> {
        Ok(self
            .analyze_roots_with_report(roots, cancel, progress)?
            .entries)
    }

    pub fn analyze_roots_with_report(
        &self,
        roots: &[CanonicalPath],
        cancel: &CancellationToken,
        progress: &(impl Fn(&CanonicalPath) + Sync),
    ) -> RegResult<BloatScanReport> {
        let entries = Mutex::new(BTreeMap::new());
        let skipped_errors =
            traversal::walk_readable_with_skips(self.backend, roots, cancel, &|path, values| {
                let bytes = values.iter().map(|v| v.data.raw_len() as u64).sum();
                entries
                    .lock()
                    .map_err(|_| poisoned("BloatAnalyzer"))?
                    .insert(
                        path.clone(),
                        BloatEntry {
                            path: path.clone(),
                            value_bytes: bytes,
                            subtree_bytes: bytes,
                            value_count: values.len() as u64,
                            subkey_count: 0,
                        },
                    );
                progress(path);
                Ok(())
            })?;
        let mut entries = entries
            .into_inner()
            .map_err(|_| poisoned("BloatAnalyzer"))?;
        let paths: Vec<_> = entries.keys().rev().cloned().collect();
        for path in paths {
            cancel.check()?;
            let bytes = entries[&path].subtree_bytes;
            if let Some(parent) = path.parent().and_then(|p| entries.get_mut(&p)) {
                parent.subtree_bytes += bytes;
                parent.subkey_count += 1;
            }
        }
        let mut entries: Vec<_> = entries.into_values().collect();
        entries.sort_by(|a, b| {
            b.subtree_bytes
                .cmp(&a.subtree_bytes)
                .then_with(|| a.path.cmp(&b.path))
        });
        let skipped_count = skipped_errors.len();
        Ok(BloatScanReport {
            entries,
            skipped_count,
            skipped_errors,
        })
    }
}
