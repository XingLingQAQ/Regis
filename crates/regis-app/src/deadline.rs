use crate::{AppError, AppResult, wake::Wake};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::Instant,
};

#[derive(Default)]
struct Schedule {
    deadline: Option<Instant>,
    stopped: bool,
}
pub(crate) struct DeadlineWake {
    shared: Arc<(Mutex<Schedule>, Condvar)>,
    worker: Option<JoinHandle<AppResult<()>>>,
}
impl DeadlineWake {
    pub fn new(wake: Wake) -> AppResult<Self> {
        let shared = Arc::new((Mutex::new(Schedule::default()), Condvar::new()));
        let schedule = shared.clone();
        let worker = std::thread::Builder::new()
            .name("regis-deadline".into())
            .spawn(move || {
                let (mutex, changed) = &*schedule;
                let mut state = mutex
                    .lock()
                    .map_err(|e| AppError::Operation(e.to_string()))?;
                while !state.stopped {
                    if let Some(deadline) = state.deadline {
                        if deadline <= Instant::now() {
                            state.deadline = None;
                            drop(state);
                            wake.wake()?;
                            state = mutex
                                .lock()
                                .map_err(|e| AppError::Operation(e.to_string()))?;
                        } else {
                            state = changed
                                .wait_timeout(
                                    state,
                                    deadline.saturating_duration_since(Instant::now()),
                                )
                                .map_err(|e| AppError::Operation(e.to_string()))?
                                .0;
                        }
                    } else {
                        state = changed
                            .wait(state)
                            .map_err(|e| AppError::Operation(e.to_string()))?;
                    }
                }
                Ok(())
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
    pub fn schedule(&self, deadline: Option<Instant>) -> AppResult<()> {
        let mut state = self
            .shared
            .0
            .lock()
            .map_err(|e| AppError::Operation(e.to_string()))?;
        if state.deadline != deadline {
            state.deadline = deadline;
            self.shared.1.notify_one();
        }
        Ok(())
    }
    pub fn stop(&mut self) -> AppResult<()> {
        self.shared
            .0
            .lock()
            .map_err(|e| AppError::Operation(e.to_string()))?
            .stopped = true;
        self.shared.1.notify_one();
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| AppError::Operation("Deadline worker panicked".into()))??;
        }
        Ok(())
    }
}
impl Drop for DeadlineWake {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            eprintln!("Deadline shutdown: {e}");
        }
    }
}
