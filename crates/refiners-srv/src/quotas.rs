use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const MAX_CONCURRENT_TASKS: usize = 1;
pub const MAX_PROTECTION_TASKS_PER_HOUR: usize = 10;
pub const PROTECTION_WINDOW: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Default)]
pub struct Quotas {
    inner: Arc<Mutex<QuotaState>>,
}

#[derive(Default)]
struct QuotaState {
    active_tasks: usize,
    protection_tasks: Vec<Instant>,
}

impl Quotas {
    pub fn acquire(&self, protection: bool) -> Result<TaskPermit, QuotaError> {
        let mut state = self.lock();
        if state.active_tasks >= MAX_CONCURRENT_TASKS {
            return Err(QuotaError::Busy);
        }
        if protection {
            let now = Instant::now();
            state
                .protection_tasks
                .retain(|timestamp| now.duration_since(*timestamp) < PROTECTION_WINDOW);
            if state.protection_tasks.len() >= MAX_PROTECTION_TASKS_PER_HOUR {
                return Err(QuotaError::ProtectionLimit);
            }
            state.protection_tasks.push(now);
        }
        state.active_tasks += 1;
        drop(state);
        Ok(TaskPermit {
            quotas: self.clone(),
        })
    }

    pub fn active_tasks(&self) -> usize {
        self.lock().active_tasks
    }

    fn lock(&self) -> MutexGuard<'_, QuotaState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub struct TaskPermit {
    quotas: Quotas,
}

impl Drop for TaskPermit {
    fn drop(&mut self) {
        let mut state = self.quotas.lock();
        state.active_tasks = state.active_tasks.saturating_sub(1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaError {
    Busy,
    ProtectionLimit,
}

impl fmt::Display for QuotaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => formatter.write_str("another AI or agent task is already running"),
            Self::ProtectionLimit => {
                formatter.write_str("the hourly data-protection task quota is exhausted")
            }
        }
    }
}

impl std::error::Error for QuotaError {}

#[cfg(test)]
mod tests {
    use super::*;

    // concurrent tasks are limited and permit drop releases
    #[test]
    fn concurrent_tasks_limited_permit_drop() {
        let quotas = Quotas::default();
        let permit = quotas.acquire(false).unwrap();
        assert_eq!(quotas.active_tasks(), 1);
        assert!(matches!(quotas.acquire(false), Err(QuotaError::Busy)));
        drop(permit);
        assert_eq!(quotas.active_tasks(), 0);
        assert!(quotas.acquire(false).is_ok());
    }

    #[test]
    fn protection_quota_is_ten_per_hour() {
        let quotas = Quotas::default();
        for _ in 0..MAX_PROTECTION_TASKS_PER_HOUR {
            let permit = quotas.acquire(true).unwrap();
            drop(permit);
        }
        assert!(matches!(
            quotas.acquire(true),
            Err(QuotaError::ProtectionLimit)
        ));
        quotas.lock().protection_tasks[0] = Instant::now() - PROTECTION_WINDOW;
        assert!(quotas.acquire(true).is_ok());
    }
}
