use crate::RegistryReader;
use crate::{CancellationToken, util::poisoned};
use rayon::prelude::*;
use regis_core::{CanonicalPath, RegError, RegResult, RegType, tx::RawValue};
use std::{collections::HashSet, sync::Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedScanEntry {
    pub path: CanonicalPath,
    pub reason: String,
}

pub(crate) fn is_link(values: &[RawValue]) -> bool {
    values.iter().any(|v| {
        v.data.reg_type() == RegType::Link
            && crate::util::fold(&v.name) == "SYMBOLICLINKVALUE".encode_utf16().collect::<Vec<_>>()
    })
}

pub(crate) fn is_invalid_path_io_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::Interrupted {
        return false;
    }
    err.kind() == std::io::ErrorKind::InvalidInput
        || err.kind() == std::io::ErrorKind::InvalidFilename
        || matches!(err.raw_os_error(), Some(123 | 161 | 206))
}

pub(crate) fn is_intermediate_link_error(err: &RegError) -> bool {
    matches!(
        err,
        RegError::Unsupported(message)
            if message.contains("intermediate registry link")
                || message.contains("intermediate native registry link")
    )
}

pub(crate) fn is_skippable_entry_error(err: &RegError) -> bool {
    if is_intermediate_link_error(err) {
        return true;
    }
    match err {
        RegError::NotFound(_) | RegError::AccessDenied(_) | RegError::InvalidPath(_) => true,
        RegError::Io(io_err) => is_invalid_path_io_error(io_err),
        RegError::Backend { code, .. } => matches!(*code, 123 | 161 | 206),
        _ => false,
    }
}

pub(crate) fn walk_readable_with_skips(
    backend: &dyn RegistryReader,
    roots: &[CanonicalPath],
    cancel: &CancellationToken,
    visit: &(impl Fn(&CanonicalPath, &[RawValue]) -> RegResult<()> + Sync),
) -> RegResult<Vec<SkippedScanEntry>> {
    let mut pending = roots.to_vec();
    let mut visited = HashSet::new();
    let mut skipped = Vec::new();
    while let Some(path) = pending.pop() {
        cancel.check()?;
        if !visited.insert(path.clone()) {
            continue;
        }
        let result = (|| {
            if backend.is_link(&path)? {
                return Ok(());
            }
            let values = backend.list_values(&path)?;
            cancel.check()?;
            visit(&path, &values)?;
            for name in backend.subkey_names(&path, cancel)? {
                match path.join(&name) {
                    Ok(child) => pending.push(child),
                    Err(err) if is_skippable_entry_error(&err) => {
                        skipped.push(SkippedScanEntry {
                            path: path.clone(),
                            reason: err.to_string(),
                        });
                    }
                    Err(err) => return Err(err),
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {}
            Err(error) if is_skippable_entry_error(&error) => {
                skipped.push(SkippedScanEntry {
                    path,
                    reason: error.to_string(),
                });
            }
            Err(error) => return Err(error),
        }
    }
    Ok(skipped)
}

/// Unlike a transactional traversal, this is a best-effort read. Keep only
/// an omission count, not an unbounded list of per-path errors.
pub(crate) fn walk_interactive(
    backend: &dyn RegistryReader,
    roots: &[CanonicalPath],
    cancel: &CancellationToken,
    read_values: bool,
    visit: &impl Fn(&CanonicalPath, &[RawValue]) -> RegResult<()>,
    skipped: &mut usize,
) -> RegResult<()> {
    let mut pending = roots.to_vec();
    let mut seen = HashSet::new();
    while let Some(path) = pending.pop() {
        cancel.check()?;
        if !seen.insert(path.clone()) {
            continue;
        }
        let result = (|| {
            if backend.is_link(&path)? {
                *skipped += 1;
                return Ok(());
            }
            let values = if read_values {
                match backend.list_values(&path) {
                    Ok(v) => v,
                    Err(e) if is_skippable_entry_error(&e) => {
                        *skipped += 1;
                        vec![]
                    }
                    Err(e) => return Err(e),
                }
            } else {
                vec![]
            };
            cancel.check()?;
            visit(&path, &values)?;
            drop(values);
            cancel.check()?;
            for name in backend.subkey_names(&path, cancel)? {
                cancel.check()?;
                match path.join(&name) {
                    Ok(p) => pending.push(p),
                    Err(e) if is_skippable_entry_error(&e) => *skipped += 1,
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {}
            Err(e) if is_skippable_entry_error(&e) => *skipped += 1,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub(crate) fn walk(
    backend: &dyn RegistryReader,
    roots: &[CanonicalPath],
    cancel: &CancellationToken,
    visit: &(impl Fn(&CanonicalPath, &[RawValue]) -> RegResult<()> + Sync),
) -> RegResult<()> {
    let visited = Mutex::new(HashSet::new());
    let roots: Vec<_> = roots
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            !roots
                .iter()
                .enumerate()
                .any(|(j, r)| i != &j && p.is_within(r) && (p != &r || *i > j))
        })
        .map(|(_, p)| p)
        .collect();
    roots
        .par_iter()
        .try_for_each(|root| walk_key(backend, root, cancel, &visited, visit))
}
fn walk_key(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    cancel: &CancellationToken,
    visited: &Mutex<HashSet<CanonicalPath>>,
    visit: &(impl Fn(&CanonicalPath, &[RawValue]) -> RegResult<()> + Sync),
) -> RegResult<()> {
    cancel.check()?;
    if !visited
        .lock()
        .map_err(|_| poisoned("traversal"))?
        .insert(path.clone())
    {
        return Ok(());
    }
    match backend.is_link(path) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) if is_intermediate_link_error(&err) => return Ok(()),
        Err(err) => return Err(err),
    }
    let values = backend.list_values(path)?;
    cancel.check()?;
    visit(path, &values)?;
    drop(values);
    cancel.check()?;
    let children = backend.subkey_names(path, cancel)?;
    children
        .par_iter()
        .try_for_each(|child| walk_key(backend, &path.join(child)?, cancel, visited, visit))
}
