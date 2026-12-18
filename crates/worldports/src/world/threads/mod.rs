//! The threads part: `Threads`, its atomics, and `Scheduled`, the mark that one part runs under
//! one `Threads`.

mod atomic;
mod none;
mod scheduler;

use core::{
    fmt::Debug,
    num::NonZeroUsize,
    ops::{Deref, DerefMut},
};
use std::{io, thread};

pub use self::{
    atomic::{AtomicFlag, AtomicPointer, AtomicWord, Word},
    none::{NoBarrier, NoCondvar, NoJoinHandle, NoMutex, NoThread, NoThreads},
    scheduler::{CellId, Scheduler, scheduler, set_scheduler},
};
use super::Leak;
use crate::Timestamp;

/// The program's threads: starting and joining them, parking, the atomics, and a mutex,
/// condition variable and barrier whose every wait has a deadline.
///
/// Every operation is a call on the part: a handle, a mutex, a condvar and a barrier
/// carry no methods. The waits follow the waiting rule: a plain verb (`join`, `lock`) never
/// waits, a `_by` form waits until a [`Timestamp`] on the world's clock, and reaching it is
/// `None`, never an error. `park_by`, `condvar_wait_by` and `barrier_wait_by` are only waits.
///
/// Every `_by` form takes a last look at its deadline: what lands as its wait times out (the
/// thread's end, the lock's release, the permit, the generation's last arrival) is answered, not
/// `None`. A notify is a hint, not a value, so [`condvar_wait_by`](Self::condvar_wait_by)
/// answers `None` at its deadline even if a notify landed then; the notify is passed on to
/// another waiter, never lost, and the caller rechecks its condition as with any condvar.
///
/// In a simulated world every call of this part, every operation on its atomics and a guard's
/// drop are scheduling points, where the simulator chooses which thread runs.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::prelude::*;
///
/// /// Counts SPX quotes on two threads, under the world's lock.
/// fn count<W: World>(w: &W) -> std::io::Result<u64> {
///     let threads = w.threads();
///     let total = std::sync::Arc::new(threads.mutex(0_u64));
///     let deadline = w.clock().now() + Duration::from_secs(5);
///     let (t, shared) = (threads.clone(), total.clone());
///     let mut h = threads.spawn("spx-count", move || {
///         *t.lock_by(&shared, deadline).expect("the lock in time") += 1;
///     })?;
///     *threads.lock_by(&total, deadline).expect("the lock in time") += 1;
///     threads.join_by(&mut h, deadline)?.expect("joined in time").expect("no panic");
///     Ok(*threads.lock(&total).expect("free"))
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a threads part: it does not implement `Threads`",
    label = "a threads part starts, joins and parks threads, and owns the locks they wait on"
)]
pub trait Threads: Clone + Send + Sync + 'static {
    /// A started thread, joined once. Inert: every operation is a part call.
    type JoinHandle<R: Send + 'static>: Send + Sync + Leak + Debug + 'static;
    /// A thread to unpark. `Clone`, so a waker can hold one per waiter.
    type Thread: Clone + Send + Sync + Debug + 'static;
    /// An atomic integer. On `Host`, std's (`Atomic<u64>` is `AtomicU64`).
    type Atomic<V: Word>: AtomicWord<V>;
    /// An atomic `bool`.
    type AtomicBool: AtomicFlag;
    /// An atomic pointer.
    type AtomicPtr<T: 'static>: AtomicPointer<T>;
    /// A mutex whose lock waits with a deadline. It does not poison.
    type Mutex<T: Send>: Send + Sync + Debug;
    /// A held mutex: reads and writes the value; its drop unlocks.
    type MutexGuard<'a, T: Send + 'a>: Deref<Target = T> + DerefMut;
    /// A condition variable, waited on with its mutex's guard.
    type Condvar: Send + Sync + Debug + 'static;
    /// A barrier of a fixed count of threads.
    type Barrier: Send + Sync + Debug + 'static;

    /// Starts a thread named `name` running `f`. A refused spawn drops `f`.
    ///
    /// # Errors
    /// `InvalidInput` for a name over 15 bytes or with a NUL; `Unsupported` from a part that
    /// starts no threads; otherwise as the thread's creation.
    fn spawn<F, R>(&self, name: &str, f: F) -> io::Result<Self::JoinHandle<R>>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static;

    /// Returns the thread `h` started, to unpark.
    fn thread_of<R: Send + 'static>(&self, h: &Self::JoinHandle<R>) -> Self::Thread;

    /// Returns the calling thread, to unpark.
    fn current(&self) -> Self::Thread;

    /// Joins `h` if its thread has ended: `Ok(None)` while it runs, never waiting.
    ///
    /// # Errors
    /// `InvalidInput` for a handle already joined; `Forked` (as `Other`) in a forked child.
    fn join<R: Send + 'static>(&self, h: &mut Self::JoinHandle<R>) -> io::Result<Option<thread::Result<R>>>;

    /// Joins `h`, waiting until its thread ends or `deadline` (`Ok(None)` then). A thread that
    /// ended as the wait timed out is joined.
    ///
    /// # Errors
    /// As [`join`](Self::join); `Unsupported` under a kernel that refuses the waits.
    fn join_by<R: Send + 'static>(&self, h: &mut Self::JoinHandle<R>, deadline: Timestamp) -> io::Result<Option<thread::Result<R>>>;

    /// Waits for the calling thread's permit until `deadline`: `Some` once an `unpark` gave it,
    /// `None` at the deadline. The permit is spent, even one given as the wait timed out.
    fn park_by(&self, deadline: Timestamp) -> Option<()>;

    /// Gives `t` its permit, waking it if it parks.
    fn unpark(&self, t: &Self::Thread);

    /// Gives the processor to another thread (`sched_yield`).
    fn yield_now(&self);

    /// Tells the processor the thread is spinning (`pause`).
    fn spin_hint(&self);

    /// Says that a poll found nothing. A simulator counts it as a hint that the thread waits; on
    /// `Host` it is nothing, not even a `pause`.
    fn idle_hint(&self);

    /// Returns a mutex holding `value`.
    fn mutex<T: Send>(&self, value: T) -> Self::Mutex<T>;

    /// Takes `m` if it is free: `None` at once if it is held.
    fn lock<'a, T: Send + 'a>(&self, m: &'a Self::Mutex<T>) -> Option<Self::MutexGuard<'a, T>>;

    /// Takes `m`, waiting until it is free or `deadline` (`None` then). A lock freed as the wait
    /// timed out is taken.
    fn lock_by<'a, T: Send + 'a>(&self, m: &'a Self::Mutex<T>, deadline: Timestamp) -> Option<Self::MutexGuard<'a, T>>;

    /// Returns a condition variable.
    fn condvar(&self) -> Self::Condvar;

    /// Unlocks `guard`'s mutex and waits on `cv` until a notify or `deadline`, then takes the
    /// mutex again by the deadline: `Some(guard)` with it held (after a notify, or woken
    /// spuriously), `None` with it not held. The caller re-checks its condition in a loop.
    ///
    /// It answers `None` at its deadline even if a notify landed then; the notify is passed on to
    /// another waiter, never lost, and the caller rechecks its condition as with any condvar.
    fn condvar_wait_by<'a, T: Send + 'a>(&self, cv: &Self::Condvar, guard: Self::MutexGuard<'a, T>, deadline: Timestamp) -> Option<Self::MutexGuard<'a, T>>;

    /// Wakes one thread waiting on `cv`.
    fn condvar_notify_one(&self, cv: &Self::Condvar);

    /// Wakes every thread waiting on `cv`.
    fn condvar_notify_all(&self, cv: &Self::Condvar);

    /// Returns a barrier of `n` threads.
    ///
    /// At most `n` threads use it, as with std's `Barrier`: a generation's count is 16 bits, so
    /// with more users a thread stalled for 65,536 generations could be counted in a later one.
    ///
    /// # Panics
    /// When `n` is over 65,535.
    fn barrier(&self, n: NonZeroUsize) -> Self::Barrier;

    /// Arrives at `b` and waits for the rest of its generation until `deadline`: `Some(true)` to
    /// the thread that completed it, `Some(false)` to the others, `None` at the deadline, when the
    /// caller has left the count. A generation completed as the wait timed out answers
    /// `Some(false)`.
    fn barrier_wait_by(&self, b: &Self::Barrier, deadline: Timestamp) -> Option<bool>;
}

/// Marks a part as scheduled by the `Threads` `T`: it may sit in one world beside `T`.
///
/// A world's every part is `Scheduled` by its `Threads`, a bound on each of `World`'s associated
/// types, so a part that blocks in the kernel never sits beside a simulated `Threads`, and a
/// simulated part never beside real threads. A part that never waits (a stand-in) is
/// `Scheduled` by every `Threads`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not scheduled by `{T}`",
    note = "every part of one world must be scheduled by the world's `Threads`: a host part beside a simulated `Threads` (or the reverse) would block the simulator or escape it"
)]
pub trait Scheduled<T: Threads> {}
