//! Fixture: `Clock` and `Timestamp` build and implement in a `#![no_std]` crate with worldports'
//! default features off. Only a crate can be `no_std`, so this cannot be a module of a test.

#![no_std]

use core::{
    future::{self, Future},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use worldports::{Clock, Timestamp};

/// A clock that moves one millisecond each time it is read: a bare-metal tick counter, in a
/// 32-bit word because small cores have no 64-bit atomics.
#[derive(Clone, Copy, Debug)]
pub struct TickClock(pub &'static AtomicU32);

impl Clock for TickClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_nanos(u64::from(self.0.fetch_add(1, Ordering::Relaxed)) * 1_000_000)
    }

    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        self.block_until(t);
        future::ready(())
    }

    fn block_until(&self, t: Timestamp) {
        while self.now() < t {}
    }
}

/// Returns the time from `start` to the clock's next reading.
#[must_use]
pub fn since<C: Clock>(clock: &C, start: Timestamp) -> Duration {
    clock.now().saturating_since(start)
}
