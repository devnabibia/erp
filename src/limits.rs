//! Overload protection, so that a busy or attacked server slows down and sheds work instead of falling over.
//!
//! Environment:
//!   MAX_IN_FLIGHT         requests handled at once before new ones get 503 (default 4000)
//!   REQUEST_TIMEOUT_SECS  longest a request may take (default 30)
//!   HASH_CONCURRENCY      password hashes computed at once, about 19 MB of memory each (default: CPU cores)
//!   REPORT_CONCURRENCY    heavy report queries running at once (default 4)
use crate::error::{AppError, Result};
use axum::{
    extract::Request,
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

fn env_or(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

async fn permit(s: &Arc<Semaphore>, wait: u64) -> Result<OwnedSemaphorePermit> {
    tokio::time::timeout(Duration::from_secs(wait), s.clone().acquire_owned())
        .await
        .ok()
        .and_then(|p| p.ok())
        .ok_or(AppError::Busy)
}

/// Every Argon2 hash or check must hold one of these. Without a cap a burst of sign-ins exhausts memory.
pub async fn hash_permit() -> Result<OwnedSemaphorePermit> {
    static S: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let s = S.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        Arc::new(Semaphore::new(env_or("HASH_CONCURRENCY", cores)))
    });
    permit(s, 20).await
}

/// Runs CPU-heavy password work off the async threads. The permit travels with the work,
/// so a client that disconnects cannot free the slot while the hash is still running.
pub async fn hashing<T: Send + 'static>(
    permit: OwnedSemaphorePermit,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<(T, OwnedSemaphorePermit)> {
    tokio::task::spawn_blocking(move || (work(), permit))
        .await
        .map_err(|_| AppError::Busy)
}

/// Caps how many password attempts for one key can be running at the same moment. The database counters
/// only record an attempt after it fails, so without this, parallel guesses all slip past the limit.
pub struct Attempt(String);

fn attempts() -> &'static Mutex<HashMap<String, u32>> {
    static M: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

impl Attempt {
    pub fn start(key: String, max: u32) -> Result<Attempt> {
        let mut m = attempts().lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(key.clone()).or_insert(0);
        if *n >= max {
            return Err(AppError::TooMany(1));
        }
        *n += 1;
        Ok(Attempt(key))
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let mut m = attempts().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.0);
            }
        }
    }
}

/// Global request cap, per-request deadline, and a small lane for expensive reports so they cannot
/// take every database connection away from the tills.
pub async fn guard(req: Request, next: Next) -> Response {
    static ALL: OnceLock<Arc<Semaphore>> = OnceLock::new();
    static REPORTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    static TIMEOUT: OnceLock<u64> = OnceLock::new();

    let path = req.uri().path();
    if path == "/health" {
        return next.run(req).await;
    }
    let heavy = path.starts_with("/reports");
    let all = ALL.get_or_init(|| Arc::new(Semaphore::new(env_or("MAX_IN_FLIGHT", 4000))));
    let Ok(_slot) = all.clone().try_acquire_owned() else {
        return AppError::Busy.into_response();
    };
    let secs = *TIMEOUT.get_or_init(|| env_or("REQUEST_TIMEOUT_SECS", 30) as u64);
    let work = async {
        let _lane = if heavy {
            let s = REPORTS.get_or_init(|| Arc::new(Semaphore::new(env_or("REPORT_CONCURRENCY", 4))));
            match permit(s, secs).await {
                Ok(p) => Some(p),
                Err(e) => return e.into_response(),
            }
        } else {
            None
        };
        next.run(req).await
    };
    tokio::time::timeout(Duration::from_secs(secs), work)
        .await
        .unwrap_or_else(|_| AppError::Busy.into_response())
}

#[cfg(test)]
mod tests {
    use super::Attempt;

    #[test]
    fn parallel_attempts_are_capped_and_released() {
        let a = Attempt::start("t".into(), 2).ok();
        let b = Attempt::start("t".into(), 2).ok();
        assert!(a.is_some() && b.is_some());
        assert!(Attempt::start("t".into(), 2).is_err());
        drop(a);
        assert!(Attempt::start("t".into(), 2).is_ok());
    }
}
