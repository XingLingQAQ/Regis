use regis_core::{RegError, RegResult};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Default)]
struct State {
    cancelled: AtomicBool,
    parents: Vec<CancellationToken>,
}
#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<State>);
impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire) || self.0.parents.iter().any(Self::is_cancelled)
    }
    pub fn linked(&self, other: &Self) -> Self {
        Self(Arc::new(State {
            cancelled: AtomicBool::new(false),
            parents: vec![self.clone(), other.clone()],
        }))
    }
    pub fn check(&self) -> RegResult<()> {
        if self.is_cancelled() {
            Err(RegError::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "registry operation cancelled",
            )))
        } else {
            Ok(())
        }
    }
}
