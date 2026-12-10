//! Time: the `Clock` a program reads, `Spawn` for its threads, `Timestamp` for deadlines,
//! `WallTime` for the calendar, and the cycle counter's `Ticks`.

use core::future::Future;
#[cfg(feature = "std")]
use std::{fmt, panic, thread};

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

/// A clock that also starts threads, so a clock that tracks a program's threads can see them
/// start.
///
/// A program that starts a worker writes `w.clock().spawn(..)` instead of
/// `std::thread::spawn(..)`. A clock that only reads time implements it with
/// `std::thread::spawn` and [`ClockJoin::new`].
#[cfg(feature = "std")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not a clock that starts threads: it does not implement `Spawn`")]
pub trait Spawn: Clock {
    /// Starts a thread running `f`; [`ClockJoin::join`] waits for it and returns its value.
    ///
    /// # Panics
    ///
    /// A clock that starts an OS thread panics when the system cannot start one, as
    /// `std::thread::spawn` does.
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T>;
}

/// A thread started by [`Spawn::spawn`], joined with [`join`](ClockJoin::join).
///
/// It holds either an OS thread's handle ([`new`](Self::new)) or any join a clock supplies
/// ([`with_join`](Self::with_join)), so a clock that runs its threads its own way (counted,
/// parked, scheduled) is not forced onto `std::thread`.
#[cfg(feature = "std")]
#[must_use = "join it, or a panic in the thread is never seen"]
pub struct ClockJoin<T> {
    join: Join<T>,
}

/// How a [`ClockJoin`] waits.
#[cfg(feature = "std")]
enum Join<T> {
    /// An OS thread.
    Thread(thread::JoinHandle<T>),
    /// A clock's own join.
    Clock(Box<dyn FnOnce() -> thread::Result<T> + Send>),
}

#[cfg(feature = "std")]
impl<T> ClockJoin<T> {
    /// Returns the join of a thread a clock started with `std::thread::spawn`.
    pub const fn new(handle: thread::JoinHandle<T>) -> Self {
        Self { join: Join::Thread(handle) }
    }

    /// Returns a join that runs `join` to wait: a clock that counts or parks its threads waits its
    /// own way, then returns the thread's value, or its panic's payload as `Err`.
    ///
    /// ```
    /// use worldports::ClockJoin;
    ///
    /// let handle = std::thread::spawn(|| 5912.25_f64);
    /// let join = ClockJoin::with_join(move || {
    ///     // A clock would mark the joiner as waiting here, then wait for the thread.
    ///     handle.join()
    /// });
    /// assert_eq!(join.join(), 5912.25);
    /// ```
    pub fn with_join(join: impl FnOnce() -> thread::Result<T> + Send + 'static) -> Self {
        Self { join: Join::Clock(Box::new(join)) }
    }

    /// Waits for the thread to finish and returns its value.
    ///
    /// # Panics
    ///
    /// Resumes the thread's panic when the thread panicked.
    pub fn join(self) -> T {
        let joined = match self.join {
            Join::Thread(handle) => handle.join(),
            Join::Clock(join) => join(),
        };
        match joined {
            Ok(value) => value,
            Err(payload) => panic::resume_unwind(payload),
        }
    }
}

#[cfg(feature = "std")]
impl<T> fmt::Debug for ClockJoin<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.join {
            Join::Thread(handle) => f.debug_struct("ClockJoin").field("thread", &handle.thread().id()).finish_non_exhaustive(),
            Join::Clock(_) => f.debug_struct("ClockJoin").field("thread", &"a clock's own").finish_non_exhaustive(),
        }
    }
}

#[cfg(test)]
mod tests;
