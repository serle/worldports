//! Time: the `Clock` a program reads, the clocks that answer it, and `Timestamp`.
//!
//! Design: .notes/design/WORLDPORTS.md §05

use core::future::Future;
#[cfg(feature = "std")]
use std::{fmt, panic, thread::JoinHandle};

#[cfg(feature = "std")]
mod manual;
#[cfg(feature = "std")]
mod system;
mod timestamp;

#[cfg(feature = "std")]
pub use self::manual::ManualClock;
#[cfg(feature = "std")]
pub use self::system::SystemClock;
pub use self::timestamp::{ParseTimestampError, Timestamp};

/// A source of time: the current instant, a future that ends at a deadline, and a blocking wait
/// until one.
///
/// A program reads time through its world, `w.clock().now()`, never through
/// `std::time` directly, so a test can hand it a clock it moves by hand (`ManualClock`).
/// Clones share one timeline: a clone kept by a worker thread and the test's own agree.
///
/// The trait needs no `std`: it builds on any target, as [`Timestamp`] does.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a clock: it does not implement `Clock`", label = "a clock implements `now`, `sleep_until` and `block_until`")]
pub trait Clock: Clone + Send + Sync + 'static {
    /// Returns the current instant on this clock.
    fn now(&self) -> Timestamp;
    /// Returns a future that ends when this clock reaches `t`, at once when it already has.
    ///
    /// On `SystemClock` it is served by a timer thread of worldports' own, not by the executor's
    /// timer; see `SystemClock`.
    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<Self>;
    /// Blocks the calling thread until this clock reaches `t`, returning at once when it already
    /// has.
    fn block_until(&self, t: Timestamp);
}

/// A clock that also starts threads, so a clock that tracks a program's threads can see them
/// start.
///
/// A program that starts a worker writes `w.clock().spawn(..)` instead of
/// `std::thread::spawn(..)`. On [`SystemClock`] and [`ManualClock`] it is `std::thread::spawn`.
#[cfg(feature = "std")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not a clock that starts threads: it does not implement `Spawn`")]
pub trait Spawn: Clock {
    /// Starts a thread running `f`; [`ClockJoin::join`] waits for it and returns its value.
    ///
    /// # Panics
    ///
    /// [`SystemClock`] and [`ManualClock`] panic when the system cannot start a thread, as
    /// `std::thread::spawn` does.
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T>;
}

/// A clock with one instance per process, which the zero-sized [`Host`] lends without storing it.
///
/// [`SystemClock`] is the process clock `Host` reads by default. A clock a test moves by hand
/// is not a process clock: it is composed into a world with `parts!`.
///
/// [`Host`]: struct@crate::Host
#[cfg(feature = "std")]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a process clock: compose it with `parts! {{ clock: .. }}`",
    label = "`Host` reads a process clock, which it never stores",
    note = "a clock a test moves by hand goes into a world through `parts!`, which stores it"
)]
pub trait ProcessClock: Spawn {
    /// Returns the process's one instance of this clock.
    fn process() -> &'static Self;
}

/// A thread started by [`Spawn::spawn`], joined with [`join`](ClockJoin::join).
#[cfg(feature = "std")]
#[must_use = "join it, or a panic in the thread is never seen"]
pub struct ClockJoin<T> {
    handle: JoinHandle<T>,
}

#[cfg(feature = "std")]
impl<T> ClockJoin<T> {
    /// Returns the join handle of a thread a clock started with `std::thread::spawn`.
    pub const fn new(handle: JoinHandle<T>) -> Self {
        Self { handle }
    }

    /// Waits for the thread to finish and returns its value.
    ///
    /// # Panics
    ///
    /// Resumes the thread's panic when the thread panicked.
    pub fn join(self) -> T {
        match self.handle.join() {
            Ok(value) => value,
            Err(payload) => panic::resume_unwind(payload),
        }
    }
}

#[cfg(feature = "std")]
impl<T> fmt::Debug for ClockJoin<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClockJoin").field("thread", &self.handle.thread().id()).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
