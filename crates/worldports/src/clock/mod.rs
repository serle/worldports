//! Time: the `Clock` a program reads, `Spawn` for its threads, and `Timestamp`.
//!
//! Design: .notes/design/WORLDPORTS.md §05

use core::future::Future;
#[cfg(feature = "std")]
use std::{fmt, panic, thread};

mod timestamp;

pub use self::timestamp::{ParseTimestampError, Timestamp};

/// A source of time: the current instant, a future that ends at a deadline, and a blocking wait
/// until one.
///
/// A program reads time through its world, `w.clock().now()`, never through `std::time`
/// directly, so a test can hand it a clock it moves by hand. Clones share one timeline: a clone
/// kept by a worker thread and the test's own agree.
///
/// The trait needs no `std`: it builds on any target, as [`Timestamp`] does.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a clock: it does not implement `Clock`", label = "a clock implements `now`, `sleep_until` and `block_until`")]
pub trait Clock: Clone + Send + Sync + 'static {
    /// Returns the current instant on this clock.
    fn now(&self) -> Timestamp;
    /// Returns a future that ends when this clock reaches `t`, at once when it already has.
    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<Self>;
    /// Blocks the calling thread until this clock reaches `t`, returning at once when it already
    /// has.
    fn block_until(&self, t: Timestamp);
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
