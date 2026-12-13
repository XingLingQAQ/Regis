use crate::{CancellationToken, util::poisoned};
use regis_core::RegResult;
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Limit {
    active: Mutex<usize>,
    available: Condvar,
}
pub(super) struct Permit<'a>(&'a Limit);
impl Limit {
    pub(super) fn acquire(&self, cancel: &CancellationToken) -> RegResult<Permit<'_>> {
        self.acquire_until(cancel, std::time::Instant::now() + DEADLINE)
    }

    fn acquire_until(
        &self,
        cancel: &CancellationToken,
        deadline: std::time::Instant,
    ) -> RegResult<Permit<'_>> {
        let mut active = self.active.lock().map_err(|_| poisoned("remote limiter"))?;
        while *active >= 4 {
            cancel.check()?;
            if std::time::Instant::now() >= deadline {
                return Err(timeout());
            }
            active = self
                .available
                .wait_timeout(active, Duration::from_millis(25))
                .map_err(|_| poisoned("remote limiter"))?
                .0;
        }
        cancel.check()?;
        *active += 1;
        Ok(Permit(self))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut active = self
            .0
            .active
            .lock()
            .expect("remote limiter poisoned during permit release");
        *active -= 1;
        self.0.available.notify_one();
    }
}
const DEADLINE: Duration = Duration::from_secs(8);
fn timeout() -> regis_core::RegError {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "remote registry request timed out",
    )
    .into()
}
// Only reads and handshakes can safely abandon a late result. A synchronous
// RPC can outlive the caller; keep its slot until it really returns. This
// global bound applies across retries, even before a connection exists.
pub(super) fn bounded<T: Send + 'static>(
    cancel: &CancellationToken,
    task: impl FnOnce(CancellationToken) -> RegResult<T> + Send + 'static,
) -> RegResult<T> {
    static SLOTS: std::sync::LazyLock<Limit> = std::sync::LazyLock::new(Limit::default);
    bounded_for(&SLOTS, cancel, DEADLINE, task)
}
fn bounded_for<T: Send + 'static>(
    slots: &'static Limit,
    cancel: &CancellationToken,
    budget: Duration,
    task: impl FnOnce(CancellationToken) -> RegResult<T> + Send + 'static,
) -> RegResult<T> {
    use std::{
        sync::mpsc::{RecvTimeoutError, sync_channel},
        time::Instant,
    };
    let deadline = Instant::now() + budget;
    let permit = slots.acquire_until(cancel, deadline)?;
    if Instant::now() >= deadline {
        return Err(timeout());
    }
    let stop = CancellationToken::new();
    let worker = cancel.linked(&stop);
    let (tx, rx) = sync_channel(1);
    std::thread::Builder::new()
        .name("regis-remote-read".into())
        .spawn(move || {
            let _slot = permit;
            let result = worker.check().and_then(|_| task(worker));
            let _ = tx.send(result);
        })?;
    loop {
        cancel.check()?;
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            stop.cancel();
            return Err(timeout());
        }
        match rx.recv_timeout(left.min(Duration::from_millis(25))) {
            Ok(result) => {
                cancel.check()?;
                return result;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::other("remote reader unexpectedly stopped").into());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[test]
    fn at_most_four_operations_are_active() {
        let limit = Limit::default();
        let active = AtomicUsize::new(0);
        let maximum = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..32 {
                let limit = &limit;
                let active = &active;
                let maximum = &maximum;
                scope.spawn(move || {
                    let _permit = limit.acquire(&CancellationToken::new()).unwrap();
                    let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                    maximum.fetch_max(n, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(2));
                    active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        assert!(maximum.load(Ordering::SeqCst) <= 4);
        assert_eq!(*limit.active.lock().unwrap(), 0);
    }
    #[test]
    fn bounded_read_retains_permit_until_the_actual_worker_returns() {
        static SLOTS: std::sync::LazyLock<Limit> = std::sync::LazyLock::new(Limit::default);
        let (tx, rx) = std::sync::mpsc::channel();
        let (done, finished) = std::sync::mpsc::channel();
        let result = bounded_for(
            &SLOTS,
            &CancellationToken::new(),
            Duration::from_millis(100),
            move |token| {
                let _ = rx.recv_timeout(Duration::from_secs(5));
                let _ = done.send(token.is_cancelled());
                Ok(())
            },
        );
        assert!(
            matches!(result,Err(regis_core::RegError::Io(e)) if e.kind()==std::io::ErrorKind::TimedOut)
        );
        assert_eq!(*SLOTS.active.lock().unwrap(), 1);
        tx.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(3)).unwrap());
    }
    #[test]
    fn cancellation_interrupts_a_saturated_wait() {
        let limit = Limit::default();
        let cancel = CancellationToken::new();
        let _permits: Vec<_> = (0..4).map(|_| limit.acquire(&cancel).unwrap()).collect();
        std::thread::scope(|scope| {
            let task = scope.spawn(|| limit.acquire(&cancel).err().unwrap());
            cancel.cancel();
            assert!(
                matches!(task.join().unwrap(),regis_core::RegError::Io(e) if e.kind()==std::io::ErrorKind::Interrupted)
            );
        });
    }
}
