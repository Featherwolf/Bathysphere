// SPDX-License-Identifier: GPL-2.0-or-later
//! Time sources.
//!
//! Two kinds of time are used in hostd, and they are deliberately separate:
//! - **Monotonic** time (timeouts, backoff, rate limits, debounces, idle stop): always
//!   `tokio::time` (`Instant`, `sleep`, `timeout`, `interval`). Tests control it with
//!   `#[tokio::test(start_paused = true)]` / `tokio::time::pause()` and `advance()`; nothing
//!   else is needed and no module wraps tokio's timers.
//! - **Wall-clock** time (Unix ms in results and files: log `ts`, `fetchedAt`, pairing
//!   `expiresAt`, device `lastSeen`, token idle expiry, `runs.json`): always
//!   [`Clock::now_ms`] through [`crate::ctx::HostCtx::now_ms`], never `SystemTime::now()`
//!   directly, so tests can set it with [`FakeClock`].

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A wall clock.
pub trait Clock: Send + Sync + fmt::Debug {
    /// Unix time in milliseconds.
    fn now_ms(&self) -> u64;
}

/// The system's real-time clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }
}

/// A settable wall clock for tests.
#[derive(Debug, Default)]
pub struct FakeClock {
    ms: AtomicU64,
}

impl FakeClock {
    /// A clock showing `ms`.
    pub fn new(ms: u64) -> FakeClock {
        FakeClock { ms: AtomicU64::new(ms) }
    }

    /// Set the time.
    pub fn set(&self, ms: u64) {
        self.ms.store(ms, Ordering::SeqCst);
    }

    /// Move the time forward.
    pub fn advance(&self, by: Duration) {
        self.ms.fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.ms.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_clock_moves_only_when_told() {
        let c = FakeClock::new(1_000);
        assert_eq!(c.now_ms(), 1_000);
        c.advance(Duration::from_secs(2));
        assert_eq!(c.now_ms(), 3_000);
        c.set(5);
        assert_eq!(c.now_ms(), 5);
    }

    #[test]
    fn system_clock_is_after_2020() {
        assert!(SystemClock.now_ms() > 1_577_836_800_000);
    }
}
