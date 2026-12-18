//! Time: the `Clock` a program reads, `Timestamp` for deadlines, `WallTime` for the calendar,
//! and the cycle counter's `Ticks`.

use core::future::Future;

mod ticks;
mod timestamp;
mod wall;

pub use self::ticks::{TickRate, TickRateError, Ticks};
pub use self::timestamp::Timestamp;
pub use self::wall::{ParseWallTimeError, WallClockId, WallTime};

/// The world's clock: the current instant for deadlines and durations, a wait until a deadline,
/// and the cycle counter.
///
/// A program reads time through its world, `w.clock().now()`, never through `std::time`
/// directly, so a test can hand it a clock it moves by hand. Clones share one timeline: a clone
/// kept by a worker thread and the test's own agree.
///
/// **The clock never steps.** `now` answers a [`Timestamp`], which an operator's `date -s` or an
/// NTP step does not move, so a deadline computed once means the same instant to every wait it
/// is passed to. The calendar time is not this clock's: it is a [`WallTime`], read from the
/// system calls (`os.clock_gettime`).
///
/// **The cycle counter.** [`ticks`](Self::ticks) is a bare counter read for measurement, and a
/// count becomes time only through [`tick_rate`](Self::tick_rate). A program calls `ticks` only
/// after `tick_rate` has answered `Ok` on the same thread: the counter can be disabled per
/// thread, and then a read faults. The provided methods describe a counter that is the clock's
/// own nanosecond reading, one tick per nanosecond; a clock over a real counter overrides all
/// three.
///
/// The trait needs no `std`: it builds on any target, as [`Timestamp`] does.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a clock: it does not implement `Clock`", label = "a clock implements `now`, `sleep_by` and `sleep_by_async`")]
pub trait Clock: Clone + Send + Sync + 'static {
    /// Returns the current instant on this clock.
    fn now(&self) -> Timestamp;

    /// Blocks the calling thread until this clock reaches `deadline`, returning at once when it
    /// already has. It is only a wait, so it has no plain form.
    fn sleep_by(&self, deadline: Timestamp);

    /// Returns a future that ends when this clock reaches `deadline`, at once when it already has.
    fn sleep_by_async(&self, deadline: Timestamp) -> impl Future<Output = ()> + Send + use<Self>;

    /// Returns the instant of this clock at which the kernel's `CLOCK_MONOTONIC` read `nanos`:
    /// what a timestamp the kernel or another process hands over on that clock (a compositor's
    /// presentation time, a fence's) is among this clock's deadlines.
    ///
    /// `None`, the provided answer, when this clock does not follow the kernel's (a clock moved
    /// by hand, tokio's, which can be paused), or when the reading is from before this clock's
    /// zero.
    #[inline]
    fn at_monotonic(&self, nanos: u64) -> Option<Timestamp> {
        let _ = nanos;
        None
    }

    /// Returns the cycle counter, unordered: the processor may read it before earlier
    /// instructions finish.
    #[inline]
    fn ticks(&self) -> Ticks {
        Ticks::from_raw(self.now().as_nanos())
    }

    /// Returns the cycle counter after every earlier instruction has finished: the edge of a
    /// measurement.
    #[inline]
    fn ticks_ordered(&self) -> Ticks {
        self.ticks()
    }

    /// Returns the cycle counter's rate, discovered at the first call and kept.
    ///
    /// # Errors
    ///
    /// A [`TickRateError`] saying why the counter's counts cannot be read as time on this
    /// thread: it is not invariant, the kernel does not use it, it is disabled for this thread,
    /// or no source of its rate answered.
    #[inline]
    fn tick_rate(&self) -> Result<TickRate, TickRateError> {
        Ok(TickRate::NANOS)
    }
}

#[cfg(test)]
mod tests;
