use regis_core::{CanonicalPath, RegError, RegResult};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now_filetime() -> u64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock predates Unix epoch");
    116_444_736_000_000_000
        + elapsed.as_secs() * 10_000_000
        + u64::from(elapsed.subsec_nanos() / 100)
}

pub(crate) use regis_core::path::canonical_fold as fold;

pub(crate) fn leaf(path: &CanonicalPath) -> &[u16] {
    path.subkey
        .rsplit(|u| *u == 92)
        .next()
        .expect("split yields one component")
}

pub(crate) fn poisoned(operation: &str) -> RegError {
    RegError::Backend {
        operation: operation.into(),
        code: 0,
        message: "registry state lock poisoned".into(),
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> RegError {
    RegError::Unsupported(message.into())
}

pub(crate) fn parent(path: &CanonicalPath) -> RegResult<CanonicalPath> {
    path.validate()?;
    path.parent()
        .ok_or_else(|| RegError::InvalidPath("operation requires a non-root key".into()))
}
