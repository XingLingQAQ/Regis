use crate::{CancellationToken, RegistryReader, traversal::is_intermediate_link_error};
use regis_core::{
    CanonicalPath, RegError, RegResult,
    model::{UndoLossReport, UnreadableSubtree},
    tx::{CapturedState, KeyImage},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SymlinkPolicy {
    /// Write/undo capture: strictly reject symbolic links because `KeyImage` cannot preserve link flags.
    Reject,
    /// Read-only snapshot capture: safely skip symbolic links and intermediate link subtrees.
    Skip,
}

pub fn capture_read(
    backend: &dyn RegistryReader,
    roots: &[CanonicalPath],
    cancel: &CancellationToken,
) -> RegResult<CapturedState> {
    capture_read_impl(backend, roots, cancel, &|| {}, SymlinkPolicy::Reject)
}

pub fn capture_read_with_progress(
    backend: &dyn RegistryReader,
    roots: &[CanonicalPath],
    cancel: &CancellationToken,
    progress: &(impl Fn() + Sync),
) -> RegResult<CapturedState> {
    capture_read_impl(backend, roots, cancel, progress, SymlinkPolicy::Skip)
}

fn capture_read_impl(
    backend: &dyn RegistryReader,
    roots: &[CanonicalPath],
    cancel: &CancellationToken,
    progress: &(impl Fn() + Sync),
    symlink_policy: SymlinkPolicy,
) -> RegResult<CapturedState> {
    let mut state = CapturedState {
        roots: roots.to_vec(),
        keys: vec![],
        losses: UndoLossReport::default(),
    };
    state.normalize()?;
    for root in roots {
        cancel.check()?;
        match backend.get_key_meta(root) {
            Ok(_) => capture_key(backend, root, cancel, &mut state, progress, symlink_policy)?,
            Err(RegError::NotFound(_)) => {}
            Err(error)
                if symlink_policy == SymlinkPolicy::Skip && is_intermediate_link_error(&error) => {}
            Err(error) => return Err(error),
        }
    }
    state.normalize()?;
    Ok(state)
}

fn capture_key(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    cancel: &CancellationToken,
    state: &mut CapturedState,
    progress: &(impl Fn() + Sync),
    symlink_policy: SymlinkPolicy,
) -> RegResult<()> {
    cancel.check()?;
    match backend.is_link(path) {
        Ok(true) => match symlink_policy {
            SymlinkPolicy::Skip => return Ok(()),
            SymlinkPolicy::Reject => {
                return Err(RegError::Unsupported(format!(
                    "core KeyImage cannot preserve symbolic-link flags: {path}"
                )));
            }
        },
        Ok(false) => {}
        Err(error)
            if symlink_policy == SymlinkPolicy::Skip && is_intermediate_link_error(&error) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error),
    }
    let meta = backend.get_key_meta(path)?;
    let values = match backend.list_values(path) {
        Err(RegError::NotFound(_)) => {
            // A value can disappear after enumeration without deleting its key.
            // Retry once; continuing churn makes the scope incomplete, not empty.
            backend.get_key_meta(path)?;
            cancel.check()?;
            match backend.list_values(path) {
                Err(RegError::NotFound(_)) => {
                    backend.get_key_meta(path)?;
                    return Err(RegError::Conflict(format!(
                        "registry values changed while capturing {path}"
                    )));
                }
                result => result?,
            }
        }
        result => result?,
    };
    let acl = match backend.read_acl(path) {
        Ok(acl) => Some(acl.sddl.into_bytes()),
        Err(RegError::AccessDenied(_)) => {
            state.losses.acl.push(path.clone());
            None
        }
        Err(error) => return Err(error),
    };
    state.keys.push(KeyImage {
        path: path.clone(),
        values,
        acl,
        last_write_time: Some(meta.last_write_filetime),
        class_name: meta.class_name,
    });
    progress();
    match backend.subkey_names(path, cancel) {
        Ok(children) => {
            for name in children {
                let child = path.join(&name)?;
                match capture_key(backend, &child, cancel, state, progress, symlink_policy) {
                    Ok(()) => {}
                    Err(RegError::AccessDenied(reason)) => {
                        state.losses.unreadable_subtrees.push(UnreadableSubtree {
                            path: child,
                            reason,
                        })
                    }
                    Err(RegError::NotFound(_)) if symlink_policy == SymlinkPolicy::Skip => {
                        match backend.get_key_meta(&child) {
                            Err(RegError::NotFound(_)) => {
                                state.keys.retain(|key| !key.path.is_within(&child));
                            }
                            Ok(_) => {
                                return Err(RegError::Conflict(format!(
                                    "unstable subtree during capture: {child}"
                                )));
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Err(RegError::AccessDenied(reason)) => {
            state.losses.unreadable_subtrees.push(UnreadableSubtree {
                path: path.clone(),
                reason,
            })
        }
        Err(RegError::NotFound(_)) if symlink_policy == SymlinkPolicy::Skip => {
            return Err(RegError::Conflict(format!(
                "subkeys changed during capture: {path}"
            )));
        }
        Err(error) => return Err(error),
    }
    Ok(())
}
