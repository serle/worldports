//! `TokioClock`: tokio's clock, for an async program on tokio.

use core::future::Future;
use std::{sync::OnceLock, thread};

use tokio::time::{self, Instant};

use worldports::{Clock, ClockJoin, Spawn, Timestamp};

use super::{ProcessClock, SystemClock};

impl Spawn for TokioClock {
    /// A plain thread: on it, this clock's `sleep_by` sleeps the thread.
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
/// `now` is `tokio::time::Instant`, which is monotonic, read against a starting timestamp, so it
/// never steps, as [`SystemClock`]'s does not; `sleep_by_async` is `tokio::time::sleep_until`
/// (tokio's timer wheel, no thread of its own), and `sleep_by` sleeps the thread (a sync wait has
/// no runtime to yield to). Its cycle counter is its nanosecond reading, so under paused time a
/// count moves only as the paused clock does.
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
    /// Creates tokio's clock, reading what [`SystemClock`] reads now. Call inside the runtime.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            start: SystemClock.now(),
        }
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
    fn sleep_by_async(&self, deadline: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        time::sleep_until(self.origin + deadline.saturating_since(self.start))
    }
    fn sleep_by(&self, deadline: Timestamp) {
        let wait = deadline.saturating_since(self.now());
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }
}
