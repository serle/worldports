//! The scheduler hook: how a simulator's scheduler sees the scheduling points made outside its
//! own parts (a hand-moved clock's reads and waits, the cells' claims and ends), and which thread
//! runs each cell's `init`.

use core::{
    cell::Cell,
    hash::{Hash, Hasher},
};
use std::thread_local;

use crate::Timestamp;

/// A simulator's scheduler, as one thread sees it: installed on each thread the simulator runs,
/// with [`set_scheduler`].
///
/// A simulated `Threads` runs one thread at a time and chooses the next at each scheduling point.
/// Its own parts make their points themselves; the hook carries the points of code that knows no
/// simulator: [`Cells`](crate::Cells) calls [`point`](Self::point) when it claims a cell, ends an
/// `init` or installs, and a clock that only the program moves reads and waits through it. The
/// cells also say which thread runs each `init` ([`init_began`](Self::init_began),
/// [`init_ended`](Self::init_ended)), so a thread waiting on a cell is an edge of the scheduler's
/// wait-for graph.
///
/// ```
/// use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
///
/// use worldports::{Scheduler, Timestamp, scheduler, set_scheduler};
///
/// /// Counts the points this thread makes.
/// struct Points(AtomicUsize);
///
/// impl Scheduler for Points {
///     fn point(&self) {
///         self.0.fetch_add(1, Relaxed);
///     }
///     fn block(&self, _until: Timestamp, ready: &dyn Fn() -> bool) {
///         while !ready() {
///             self.point();
///         }
///     }
///     fn advanced(&self, _: Timestamp) {}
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
    /// `until` is the sleeper's deadline on a hand-moved clock. Only the program moves that clock,
    /// so `until` wakes nobody: the scheduler evaluates `ready` again after each
    /// [`advanced`](Self::advanced). It is there to release the sleepers in the order they are due,
    /// and to name them in a report.
    /// It evaluates `ready` only on the blocked thread.
    fn block(&self, until: Timestamp, ready: &dyn Fn() -> bool);

    /// Tells the scheduler that a hand-moved clock moved to `to`: each thread blocked in it
    /// evaluates its `ready` again, and the scheduler runs what is due by then.
    fn advanced(&self, to: Timestamp);

    /// Tells the scheduler that this thread has begun running `cell`'s `init`: until
    /// [`init_ended`](Self::init_ended) names the same cell, a thread waiting on the cell's word
    /// (through the world's `Os::futex_wait_by`) waits for this thread. A thread may run several
    /// `init`s nested, up to [`MAX_NESTED_INITS`](crate::MAX_NESTED_INITS), and they end
    /// innermost first.
    ///
    /// It is called for every cell the thread claims, a world's or the process's: a thread of
    /// `Host` that carries a scheduler is told of the process's cells, whose waits go through the
    /// kernel's futex and never reach it. The cells call it right after the claim, with no
    /// scheduling point between. An implementation makes no scheduling point and no world call in
    /// it, and should not unwind; if it does, the cell is left empty, as when `init` panics. The
    /// default does nothing, for a scheduler that keeps no wait-for graph.
    fn init_began(&self, cell: CellId) {
        let _ = cell;
    }

    /// Tells the scheduler that this thread's `init` of `cell` has ended: the cell is done (by this
    /// `init` or an `install`), or empty again because `init` unwound.
    ///
    /// The cells call it right after the word moves, or fails to move because an `install` moved
    /// it first, and before they wake its waiters, with no scheduling point between, on the
    /// unwinding path too. An implementation makes no scheduling point and no world call in it,
    /// and must not unwind: on the unwinding path a second panic aborts the process. The default
    /// does nothing.
    fn init_ended(&self, cell: CellId) {
        let _ = cell;
    }
}

/// A cell whose `init` a thread is running, as the scheduler hook names it: the address of its
/// state word, and the type of the value its `init` makes. It compares and hashes by the address.
///
/// It grants no access to the cell: a scheduler keeps it in its wait-for graph, and names the
/// cell in a report by [`value_type`](Self::value_type).
#[derive(Clone, Copy, Debug)]
pub struct CellId {
    word: usize,
    value_type: &'static str,
}

impl CellId {
    /// Returns the id of the cell whose state word is at `word`, valued `value_type`.
    pub(crate) const fn new(word: usize, value_type: &'static str) -> Self {
        Self { word, value_type }
    }

    /// Returns the address of the cell's state word: equal to `ptr::from_ref(word).addr()` for the
    /// `word` that the world's [`Os::futex_wait_by`](crate::Os::futex_wait_by) and
    /// [`futex_wake`](crate::Os::futex_wake) receive for this cell.
    #[must_use]
    pub const fn word_addr(self) -> usize {
        self.word
    }

    /// Returns the type of the cell's value, as [`core::any::type_name`] prints it, for a report.
    #[must_use]
    pub const fn value_type(self) -> &'static str {
        self.value_type
    }
}

/// Two ids are equal when they name one state word.
impl PartialEq for CellId {
    fn eq(&self, other: &Self) -> bool {
        self.word == other.word
    }
}

impl Eq for CellId {}

impl Hash for CellId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.word.hash(state);
    }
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
