//! `TokioClock`: tokio's clock, for an async program on tokio.
//!
//! Design: .notes/design/WORLDPORTS.md §05

use core::future::Future;
use std::{sync::OnceLock, thread};

use tokio::time::{self, Instant};

use worldports::{Clock, ClockJoin, Spawn, Timestamp};

use super::{ProcessClock, SystemClock};

impl Spawn for TokioClock {
    /// A plain thread: on it, this clock's `block_until` sleeps the thread.
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T> {
        ClockJoin::new(thread::spawn(f))
    }
}

impl ProcessClock for TokioClock {
    /// tokio's clock as the process first read it (`TokioClock::new()`, inside the runtime).
    #[inline]
    fn process() -> &'static Self {
        static ONE: OnceLock<TokioClock> = OnceLock::new();
        ONE.get_or_init(TokioClock::new)
    }
}

/// tokio's clock (feature `tokio`), for an async program on tokio.
///
/// `now` is `tokio::time::Instant` read against a starting timestamp, `sleep_until` is
/// `tokio::time::sleep_until` (tokio's timer wheel, no thread of its own), and `block_until`
/// sleeps the thread (a sync wait has no runtime to yield to).
///
/// Under `#[tokio::test(start_paused = true)]` the same clock is paused time: **it auto-advances
/// when the runtime is idle, so it is not strictly test-driven**. [`ManualClock`](crate::ManualClock)
/// is the clock a test moves by hand.
#[derive(Clone, Copy, Debug)]
pub struct TokioClock {
    origin: Instant,
    start: Timestamp,
}

impl TokioClock {
    /// Creates tokio's clock, reading the system's wall time now. Call inside the runtime.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            start: SystemClock.now(),
        }
    }
    /// Returns tokio's clock, reading `rfc3339` now: for a test under paused time, with the
    /// start written as a literal.
    ///
    /// # Panics
    ///
    /// When the text is not RFC 3339; a computed start goes through [`TokioClock::starting`].
    #[must_use]
    #[track_caller]
    pub fn at(rfc3339: &str) -> Self {
        Self::starting(Timestamp::parse_rfc3339(rfc3339).unwrap_or_else(|e| panic!("TokioClock::at({rfc3339:?}): {e}")))
    }
    /// Returns tokio's clock, reading `start` now.
    #[must_use]
    pub fn starting(start: Timestamp) -> Self {
        Self { origin: Instant::now(), start }
    }
}

impl Default for TokioClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for TokioClock {
    #[inline]
    fn now(&self) -> Timestamp {
        self.start + Instant::now().saturating_duration_since(self.origin)
    }
    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        time::sleep_until(self.origin + t.saturating_since(self.start))
    }
    fn block_until(&self, t: Timestamp) {
        let wait = t.saturating_since(self.now());
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }
}
