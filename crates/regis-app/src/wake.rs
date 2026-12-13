use crate::{AppError, AppResult};
use std::sync::{Arc, Mutex};

type Callback = Arc<dyn Fn() -> AppResult<()> + Send + Sync>;

#[derive(Clone, Default)]
pub struct Wake(Arc<Mutex<Option<Callback>>>);

impl Wake {
    pub fn connect(
        &self,
        callback: impl Fn() -> AppResult<()> + Send + Sync + 'static,
    ) -> AppResult<()> {
        *self
            .0
            .lock()
            .map_err(|e| AppError::Operation(e.to_string()))? = Some(Arc::new(callback));
        self.wake()
    }
    pub fn wake(&self) -> AppResult<()> {
        if let Some(callback) = &*self
            .0
            .lock()
            .map_err(|e| AppError::Operation(e.to_string()))?
        {
            callback()?;
        }
        Ok(())
    }
}
