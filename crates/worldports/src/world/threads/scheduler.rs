//! The scheduler hook: how a simulator's scheduler sees the scheduling points made outside its
//! own parts (a hand-moved clock's reads and waits, the cells' claims and ends).

use core::cell::Cell;
use std::thread_local;

/// A simulator's scheduler, as one thread sees it: installed on each thread the simulator runs,
/// with [`set_scheduler`].
///
/// A simulated `Threads` runs one thread at a time and chooses the next at each scheduling point.
/// Its own parts make their points themselves; the hook carries the points of code that knows no
/// simulator: [`Cells`](crate::Cells) calls [`point`](Self::point) when it claims a cell, ends an
/// `init` or installs, and a clock that only the program moves reads and waits through it.
///
/// ```
/// use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
///
/// use worldports::{Scheduler, scheduler, set_scheduler};
///
/// /// Counts the points this thread makes.
/// struct Points(AtomicUsize);
///
/// impl Scheduler for Points {
///     fn point(&self) {
///         self.0.fetch_add(1, Relaxed);
///     }
///     fn block(&self, ready: &dyn Fn() -> bool) {
///         while !ready() {
///             self.point();
///         }
///     }
///     fn wake_all(&self) {}
/// }
///
/// static POINTS: Points = Points(AtomicUsize::new(0));
///
/// let previous = set_scheduler(Some(&POINTS));
/// if let Some(s) = scheduler() {
///     s.point();
/// }
/// assert_eq!(POINTS.0.load(Relaxed), 1);
/// set_scheduler(previous); // a run's end restores what was there
/// ```
pub trait Scheduler: Send + Sync + 'static {
    /// Marks a scheduling point: the scheduler may run another thread before it returns.
    ///
    /// It may unwind, as a simulator does to end a stopped run, and so may
    /// [`block`](Self::block). The cells stay sound when it does: each of their points is made
    /// where no claim is half-taken, so an unwind leaves no mark and no claim behind, and a
    /// cell's guard makes no point while its thread is already panicking.
    fn point(&self);

    /// Blocks this thread in the scheduler until `ready()` holds, running other threads
    /// meanwhile.
    ///
    /// It takes no deadline: the deadline it serves is a hand-moved clock's, which only the program
    /// moves, so the scheduler evaluates `ready` again after each [`wake_all`](Self::wake_all).
    /// It evaluates `ready` only on the blocked thread.
    fn block(&self, ready: &dyn Fn() -> bool);

    /// Tells the scheduler that a hand-moved clock moved: each thread blocked in it evaluates its
    /// `ready` again.
    fn wake_all(&self);
}

thread_local! {
    /// This thread's scheduler: a const initialiser and no destructor, so reading it is one load
    /// and it is never gone, even in a later thread-local's destructor.
    static SCHEDULER: Cell<Option<&'static dyn Scheduler>> = const { Cell::new(None) };
}

/// Installs `s` as this thread's scheduler, `None` removing it, and returns the one it replaces,
/// which a simulator restores at a run's end.
pub fn set_scheduler(s: Option<&'static dyn Scheduler>) -> Option<&'static dyn Scheduler> {
    SCHEDULER.replace(s)
}

/// Returns this thread's scheduler: `None` outside a simulator, and on every thread of `Host`.
#[inline]
#[must_use]
pub fn scheduler() -> Option<&'static dyn Scheduler> {
    SCHEDULER.get()
}
