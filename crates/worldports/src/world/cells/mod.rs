//! Cells: a value a library keeps once per world (a resolved symbol, a device's gate), read with
//! [`World::cached`], [`World::cached_by`] and [`World::install`], and the store every world
//! forwards those calls to, [`Cells`].

mod fork;
#[cfg(test)]
mod hook_tests;
#[cfg(all(test, worldports_loom))]
mod loom_models;
mod slot;
mod store;
#[cfg(test)]
mod tests;

use core::{
    any, fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    ptr,
    sync::atomic::Ordering::Acquire,
};
use std::boxed::Box;

use self::slot as steps;
pub use self::{fork::enter_forked_child, slot::MAX_NESTED_INITS};
use self::{
    fork::{CLAIMS, ProcessGeneration},
    slot::{Slot, Waiter},
    store::Store,
};
use super::{CellId, NoThreads, Os, Scheduled, Threads, World, scheduler};
use crate::Timestamp;

/// A value kept once per world: a library's `static` that it reads through a world, as
/// `w.cached(&CELL, init)`, never directly.
///
/// ```
/// use worldports::{World, WorldCell};
///
/// /// An SPX order book, built once per world.
/// struct OrderBook {
///     symbol: &'static str,
/// }
///
/// static BOOK: WorldCell<OrderBook> = WorldCell::new();
///
/// fn book<W: World>(w: &W) -> Option<&'static OrderBook> {
///     w.cached(&BOOK, || OrderBook { symbol: "SPX" }) // `None` while another thread builds it
/// }
/// ```
///
/// It holds a state word and a value pointer, and has no `get`, `set` or `get_or_init`, so a
/// read that bypasses the world does not compile:
///
/// ```compile_fail,E0599
/// use worldports::WorldCell;
///
/// static BOOK: WorldCell<u32> = WorldCell::new();
/// let _ = BOOK.get();
/// ```
///
/// It is never zero-sized, so two cells are two addresses: a world's own cells are keyed by the
/// cell's address.
pub struct WorldCell<T> {
    slot: Slot,
    value: PhantomData<T>,
}

const _: () = assert!(size_of::<WorldCell<()>>() > 0, "a cell is never zero-sized: its address is its key");

impl<T> WorldCell<T> {
    /// Returns an empty cell.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slot: Slot::new(),
            value: PhantomData,
        }
    }
}

impl<T> Default for WorldCell<T> {
    /// Returns an empty cell: [`WorldCell::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// Shows the value's type only: reading the cell needs a world.
impl<T> fmt::Debug for WorldCell<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WorldCell<{}>", any::type_name::<T>())
    }
}

mod sealed {
    /// Closes [`CellScope`](super::CellScope) to the two scopes.
    pub trait Sealed {}
}

/// Where a world's cells keep their values: [`PerWorld`], its own, or [`PerProcess`], the
/// process's, shared with every world that names them.
pub trait CellScope: sealed::Sealed + Copy + fmt::Debug + Send + Sync + 'static {}

/// A world's own cells: a value cached in one world is never seen by another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PerWorld {}

/// The process's cells, the statics themselves: every world that names them shares their values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PerProcess {}

impl sealed::Sealed for PerWorld {}
impl sealed::Sealed for PerProcess {}
impl CellScope for PerWorld {}
impl CellScope for PerProcess {}

/// A world's cells: where its [`World::cached`], [`World::cached_by`] and [`World::install`] keep
/// their values. Every world forwards the three calls here, passing itself.
///
/// [`Cells::PROCESS`] is the process's, the statics themselves; [`Cells::new`] makes a world's
/// own. It is `Copy`: a pointer to a store kept for the rest of the process, so a copy of a world
/// is the same world.
///
/// ```
/// use worldports::{Cells, World, WorldCell};
///
/// static FACT: WorldCell<u32> = WorldCell::new();
///
/// fn spx_lot<W: World>(w: &W, cells: Cells) -> Option<&'static u32> {
///     cells.cached(w, &FACT, || 100)
/// }
/// ```
///
/// **One mechanism for every world.** A cell's slot in a world is a state word (empty, running
/// in a fork generation, or done) and a value pointer, with no lock. A look reads the pointer
/// first: set, it is the answer. Empty, it claims the word, runs `init`, publishes by one
/// compare-exchange from null, marks the word done and wakes the waiters, if a thread is
/// counted as waiting: a cell no thread waited for makes no [`Os::futex_wake`]. Running, by another
/// thread, it answers `None` ([`Cells::cached`]) or waits on the world's [`Os`] futex to its
/// deadline ([`Cells::cached_by`]). A look from inside the cell's own `init` panics. A panicking
/// `init` leaves the cell empty. A forked child takes a new generation, so a mark left by a
/// thread the child does not have reads as empty there; the forking thread's own claims are
/// re-marked by a `pthread_atfork` child handler registered at load.
///
/// **Scheduling points.** A claim, an answer of `None`, the end of an `init` and an install each
/// make one through the thread's [`Scheduler`](crate::Scheduler), when a simulator installed one;
/// a look that finds the value makes none, so a hot caller pays no hand-off. The scheduler is also
/// told which thread runs each `init`
/// ([`init_began`](crate::Scheduler::init_began), [`init_ended`](crate::Scheduler::init_ended)),
/// for the cells of a world and of the process alike.
///
/// **Scope is a type.** `Cells<PerProcess>` is [`Scheduled`] only by the kernel's threads, and
/// each method is bounded by `Self: Scheduled<W::Threads>`, so a world with a simulated
/// `Threads` cannot share a cell with the process:
///
/// ```compile_fail,E0277
/// use worldports::{Cells, World, WorldCell};
///
/// static FACT: WorldCell<u32> = WorldCell::new();
///
/// fn any_world<W: World>(w: &W) -> Option<&'static u32> {
///     Cells::PROCESS.cached(w, &FACT, || 1) // a world whose threads the process's cells don't know
/// }
/// ```
///
/// **Kept for the rest of the process.** A world's buckets (about 2 KiB, made at its first
/// look) and every value cached in it are never freed: a value is a leaked box whose `Drop` never
/// runs, as a `&'static T` answer requires.
pub struct Cells<S: CellScope = PerWorld> {
    store: Option<&'static Store>,
    scope: PhantomData<fn() -> S>,
}

impl<S: CellScope> Clone for Cells<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: CellScope> Copy for Cells<S> {}

impl Cells<PerWorld> {
    /// Returns a world's own cells, shared with no other world: one store, kept from here.
    #[must_use]
    pub fn new() -> Self {
        Self {
            store: Some(Store::kept()),
            scope: PhantomData,
        }
    }
}

impl Default for Cells<PerWorld> {
    /// Returns a world's own cells: [`Cells::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl Cells<PerProcess> {
    /// The process's cells: the statics themselves, shared by every world that names them.
    pub const PROCESS: Self = Self { store: None, scope: PhantomData };
}

impl<S: CellScope> Cells<S> {
    /// Returns `cell`'s value in world `w`, running `init` when the cell is empty: `None` only
    /// while another thread of the process is running `init` for that cell in this world. It
    /// never waits.
    ///
    /// # Panics
    ///
    /// From inside the cell's own `init` (re-entrant initialisation), naming the type; when this
    /// thread is already inside [`MAX_NESTED_INITS`] initialisers; and with `init`'s own panic,
    /// after leaving the cell empty.
    #[inline]
    pub fn cached<W: World, T: Send + Sync + 'static>(&self, w: &W, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T>
    where
        Self: Scheduled<W::Threads>,
    {
        self.look(|| w.os(), cell, None, init)
    }

    /// Returns `cell`'s value in world `w` as [`Cells::cached`] does, waiting on the world's
    /// futex while another thread runs `init`: `None` only once `deadline` passes on the world's
    /// clock. Like every `_by` form it takes a last look at the deadline: a value published as
    /// the wait timed out is answered.
    ///
    /// # Panics
    ///
    /// As [`Cells::cached`].
    #[inline]
    pub fn cached_by<W: World, T: Send + Sync + 'static>(&self, w: &W, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T>
    where
        Self: Scheduled<W::Threads>,
    {
        self.look(|| w.os(), cell, Some(deadline), init)
    }

    /// Publishes `value` as `cell`'s value in world `w` unless one is published already, marks
    /// the cell done, and returns the stored value. It always answers and never waits: an `init`
    /// running in another thread loses, and drops its own value.
    #[inline]
    pub fn install<W: World, T: Send + Sync + 'static>(&self, w: &W, cell: &'static WorldCell<T>, value: T) -> &'static T
    where
        Self: Scheduled<W::Threads>,
    {
        self.put(w.os(), cell, value)
    }

    /// Looks up `cell` in this store, waiting on `os`'s futex to `deadline` if there is one. The
    /// world's `Os` is asked for only past the done read.
    #[inline]
    fn look<'o, O: Os + 'o, T: Send + Sync + 'static>(&self, os: impl FnOnce() -> &'o O, cell: &'static WorldCell<T>, deadline: Option<Timestamp>, init: impl FnOnce() -> T) -> Option<&'static T> {
        let slot = self.slot(cell);
        if let Some(value) = done(slot) {
            return Some(value);
        }
        claim(os(), slot, deadline, init)
    }

    /// Installs `value` as `cell`'s, waking the waiters on `os`'s futex.
    #[expect(unsafe_code, reason = "a slot's published value, typed by its cell")]
    fn put<O: Os, T: Send + Sync + 'static>(&self, os: &O, cell: &'static WorldCell<T>, value: T) -> &'static T {
        let slot = self.slot(cell);
        let waiter = OsWaiter { os, deadline: None };
        // SAFETY: the box is this call's own, never published, and `discard::<T>` frees a `Box<T>`.
        let stored = unsafe { steps::install(slot, &waiter, boxed(value), discard::<T>) };
        // SAFETY: the slot's value is a leaked `Box<T>`: the slot is typed by `cell`.
        unsafe { value_of(stored) }
    }

    /// Returns this world's slot for `cell`.
    #[inline]
    fn slot<T: 'static>(&self, cell: &'static WorldCell<T>) -> &'static Slot {
        match self.store {
            None => &cell.slot,
            Some(store) => store.slot::<T>(ptr::from_ref(cell).addr()),
        }
    }
}

/// Two cells are equal when they are the same world's (or both the process's).
impl<S: CellScope> PartialEq for Cells<S> {
    fn eq(&self, other: &Self) -> bool {
        match (self.store, other.store) {
            (Some(a), Some(b)) => ptr::eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}

impl<S: CellScope> Eq for Cells<S> {}

impl<S: CellScope> Hash for Cells<S> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.store.map(|s| ptr::from_ref(s).addr()).hash(state);
    }
}

impl<S: CellScope> fmt::Debug for Cells<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.store {
            Some(store) => write!(f, "Cells(world {:#x})", ptr::from_ref(store).addr()),
            None => f.write_str("Cells::PROCESS"),
        }
    }
}

// The process's cells sit only beside the kernel's threads; a world's own beside any.
impl Scheduled<NoThreads> for Cells<PerProcess> {}
impl<T: Threads> Scheduled<T> for Cells<PerWorld> {}

/// Returns whether world `w` keeps its cells in the process's, shared with every other world
/// that does (`Host` among them).
///
/// It installs a private probe value into `w` and reads the probe's own static: one
/// [`World::install`], so on a world with its own cells the first call makes its buckets and keeps
/// one value for the process. It is a setup-time check.
#[must_use]
pub fn shares_process_values<W: World>(w: &W) -> bool {
    static PROBE: WorldCell<u8> = WorldCell::new();
    let answered = w.install(&PROBE, 1);
    ptr::eq(PROBE.slot.value.load(Acquire).cast_const().cast::<u8>(), answered)
}

/// A world's futex as the cells' waiter, with the call's deadline (`None` for a call that never
/// waits).
struct OsWaiter<'a, O> {
    os: &'a O,
    deadline: Option<Timestamp>,
}

impl<O: Os> Waiter<Slot> for OsWaiter<'_, O> {
    fn sleeps(&self) -> bool {
        self.deadline.is_some()
    }

    fn wait(&self, slot: &Slot, seen: u32) -> bool {
        self.deadline.is_some_and(|by| self.os.futex_wait_by(&slot.state, seen, by).is_some())
    }

    fn wake(&self, slot: &Slot) {
        self.os.futex_wake(&slot.state, u32::MAX);
    }

    fn point(&self) {
        if let Some(s) = scheduler() {
            s.point();
        }
    }

    fn init_began(&self, slot: &Slot, value_type: &'static str) {
        if let Some(s) = scheduler() {
            s.init_began(cell_id(slot, value_type));
        }
    }

    fn init_ended(&self, slot: &Slot, value_type: &'static str) {
        if let Some(s) = scheduler() {
            s.init_ended(cell_id(slot, value_type));
        }
    }
}

/// Returns the id the scheduler hook names `slot` by: the address of the word the world's futex
/// is handed.
fn cell_id(slot: &Slot, value_type: &'static str) -> CellId {
    CellId::new(ptr::from_ref(&slot.state).addr(), value_type)
}

/// Returns the slot's value when it is published: the done read, one `Acquire` load.
#[inline]
#[expect(unsafe_code, reason = "a slot's published value, typed by its cell")]
fn done<T>(slot: &Slot) -> Option<&'static T> {
    let value = slot.value.load(Acquire);
    // SAFETY: a published value is a leaked `Box<T>`: the slot is typed by its cell, a world's
    // own slot checked against `T` when it was found.
    (!value.is_null()).then(|| unsafe { value_of(value) })
}

/// The claim path: out of line, so the done read inlines.
#[inline(never)]
#[expect(unsafe_code, reason = "a slot's published value, typed by its cell")]
fn claim<O: Os, T: Send + Sync + 'static>(os: &O, slot: &'static Slot, deadline: Option<Timestamp>, init: impl FnOnce() -> T) -> Option<&'static T> {
    let waiter = OsWaiter { os, deadline };
    let answer = CLAIMS.with(|claims| steps::look(slot, claims, &ProcessGeneration, &waiter, any::type_name::<T>(), || boxed(init()), discard::<T>));
    // SAFETY: as in `done`.
    answer.map(|value| unsafe { value_of(value) })
}

/// Returns `value` in a leaked box, as a slot holds it.
fn boxed<T>(value: T) -> *mut () {
    Box::into_raw(Box::new(value)).cast()
}

/// Frees a value that lost the publication.
///
/// # Safety
///
/// `value` is a `Box<T>` made by [`boxed`] and never published, so no other thread has seen it.
#[expect(unsafe_code, reason = "a box the losing call made and never published")]
unsafe fn discard<T>(value: *mut ()) {
    // SAFETY: the caller's promise: this call's own `Box<T>`.
    drop(unsafe { Box::from_raw(value.cast::<T>()) });
}

/// Returns the value a slot holds.
///
/// # Safety
///
/// `value` is a published value of a slot typed `T`: a leaked `Box<T>`, never freed.
#[expect(unsafe_code, reason = "a slot's published value, typed by its cell")]
unsafe fn value_of<T>(value: *mut ()) -> &'static T {
    // SAFETY: the caller's promise: a leaked `Box<T>`, live for the rest of the process.
    unsafe { &*value.cast_const().cast::<T>() }
}
