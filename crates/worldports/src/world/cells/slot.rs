//! One cell's state word and value pointer in one world, and the steps every look, claim, end of
//! `init` and install takes on them, written once over the atomics so the loom models run the
//! same code.

use core::{
    cell::Cell,
    mem, ptr,
    sync::atomic::{
        AtomicPtr, AtomicU32,
        Ordering::{self, Acquire, Relaxed, Release, SeqCst},
    },
};
use std::thread;

/// The deepest nesting of initialisers one thread may be inside at once: a claim past it panics.
pub const MAX_NESTED_INITS: usize = 16;

/// The cell has no value and no thread is initialising it.
pub(crate) const EMPTY: u32 = 0;
/// The cell's value is published.
pub(crate) const DONE: u32 = 1;

/// Returns the running mark of fork generation `generation` (at least 1, so the mark is neither
/// [`EMPTY`] nor [`DONE`]).
#[inline]
pub(crate) const fn running(generation: u32) -> u32 {
    generation + 1
}

/// The atomic operations the steps take on one slot's state word and value pointer.
pub(crate) trait Atoms {
    /// Loads the state word.
    fn load_state(&self, order: Ordering) -> u32;
    /// Stores `new` in the state word if it is `current`.
    fn swap_state(&self, current: u32, new: u32, success: Ordering) -> Result<u32, u32>;
    /// Stores `v` in the state word.
    fn store_state(&self, v: u32, order: Ordering);
    /// Loads the value pointer.
    fn load_value(&self, order: Ordering) -> *mut ();
    /// Stores `new` in the value pointer if it is null; answers the pointer already there if not.
    fn publish(&self, new: *mut (), success: Ordering, failure: Ordering) -> Result<(), *mut ()>;
    /// Adds the calling thread to the count of threads that may be asleep on the state word.
    fn add_waiter(&self);
    /// Takes the calling thread off that count.
    fn remove_waiter(&self);
    /// Returns whether a thread may be asleep on the state word.
    fn has_waiters(&self) -> bool;
}

/// How a call waits for a cell another thread is initialising: the world's futex, with the
/// call's deadline.
pub(crate) trait Waiter<S> {
    /// Returns whether a [`wait`](Self::wait) may sleep: `false` for a call that never waits.
    fn sleeps(&self) -> bool;
    /// Sleeps while `slot`'s state word is `seen`, until a wake or the deadline: `false` only at
    /// the deadline, and at once for a call that never waits. It may return early.
    fn wait(&self, slot: &S, seen: u32) -> bool;
    /// Wakes every thread sleeping on `slot`'s state word.
    fn wake(&self, slot: &S);
    /// Makes a scheduling point: where a simulator's scheduler may switch threads.
    fn point(&self);
    /// Tells the thread's scheduler that this thread has begun `slot`'s `init`, whose value is a
    /// `value_type`. It makes no point.
    fn init_began(&self, slot: &S, value_type: &'static str);
    /// Tells the thread's scheduler that this thread's `init` of `slot` has ended. It makes no
    /// point.
    fn init_ended(&self, slot: &S, value_type: &'static str);
}

/// The process's fork generation, as the steps read it.
pub(crate) trait Generation {
    /// Returns the current generation (at least 1).
    fn current(&self) -> u32;
}

/// One world's state word and value pointer for one cell, and the count of the threads that
/// may be asleep on the word.
///
/// **The count is what lets a move of the word skip the wake.** A waiter adds itself, reads the
/// word again, sleeps only if it still reads the running mark, and takes itself off when the
/// futex returns. Whoever moves the word off a running mark loads the count after the move, and
/// wakes only if it is not zero. The two orders close the race: the add comes before the read
/// and the load after the move, all four sequentially consistent, so a waiter that went to
/// sleep on the old word was counted before the load. The count may
/// over-read (a forked child inherits the additions of threads it does not have), which costs
/// a wake and loses none; it never under-reads.
#[derive(Debug)]
pub(crate) struct Slot {
    pub(crate) state: AtomicU32,
    waiters: AtomicU32,
    pub(crate) value: AtomicPtr<()>,
}

impl Slot {
    /// Returns an empty slot.
    pub(crate) const fn new() -> Self {
        Self {
            state: AtomicU32::new(EMPTY),
            waiters: AtomicU32::new(0),
            value: AtomicPtr::new(ptr::null_mut()),
        }
    }
}

impl Atoms for Slot {
    #[inline]
    fn load_state(&self, order: Ordering) -> u32 {
        self.state.load(order)
    }
    #[inline]
    fn swap_state(&self, current: u32, new: u32, success: Ordering) -> Result<u32, u32> {
        self.state.compare_exchange(current, new, success, Relaxed)
    }
    #[inline]
    fn store_state(&self, v: u32, order: Ordering) {
        self.state.store(v, order);
    }
    #[inline]
    fn load_value(&self, order: Ordering) -> *mut () {
        self.value.load(order)
    }
    #[inline]
    fn publish(&self, new: *mut (), success: Ordering, failure: Ordering) -> Result<(), *mut ()> {
        self.value.compare_exchange(ptr::null_mut(), new, success, failure).map(drop)
    }
    #[inline]
    fn add_waiter(&self) {
        // SeqCst: ordered before this thread's compare of the word, and against the load in
        // `has_waiters` that follows another thread's move of it.
        self.waiters.fetch_add(1, SeqCst);
    }
    #[inline]
    fn remove_waiter(&self) {
        // Release: a late decrement only leaves the count over-reading for a moment.
        self.waiters.fetch_sub(1, Release);
    }
    #[inline]
    fn has_waiters(&self) -> bool {
        // SeqCst: ordered after this thread's move of the word, and against `add_waiter`.
        self.waiters.load(SeqCst) != 0
    }
}

/// A thread counted on a slot for as long as it may be asleep on the word: its drop, by return
/// or by an unwind out of the wait, takes it off the count.
struct Counted<'a, S: Atoms>(&'a S);

impl<'a, S: Atoms> Counted<'a, S> {
    fn on(slot: &'a S) -> Self {
        slot.add_waiter();
        Self(slot)
    }
}

impl<S: Atoms> Drop for Counted<'_, S> {
    fn drop(&mut self) {
        self.0.remove_waiter();
    }
}

/// Wakes the threads asleep on `slot`'s word, if the count says there may be one: the step after
/// every move of the word off a running mark. An initialisation no thread waited for makes no
/// wake.
#[inline]
fn wake_waiters<S: Atoms, W: Waiter<S>>(slot: &S, waiter: &W) {
    if slot.has_waiters() {
        waiter.wake(slot);
    }
}

/// The cells one thread is initialising, innermost last: written only by its own thread, and
/// read by the fork handler in a child, where that thread is the only one.
///
/// It needs no destructor, so a thread-local of it is never gone, even in a later thread-local's
/// destructor.
pub(crate) struct Claims<'a, S> {
    slots: [Cell<Option<&'a S>>; MAX_NESTED_INITS],
    len: Cell<usize>,
}

impl<'a, S> Claims<'a, S> {
    /// Returns an empty list.
    pub(crate) const fn new() -> Self {
        Self {
            slots: [const { Cell::new(None) }; MAX_NESTED_INITS],
            len: Cell::new(0),
        }
    }

    /// Adds `slot`, innermost.
    ///
    /// # Panics
    ///
    /// When the thread is already inside [`MAX_NESTED_INITS`] initialisers.
    pub(crate) fn push(&self, slot: &'a S) {
        let len = self.len.get();
        let Some(entry) = self.slots.get(len) else {
            panic!("more than {MAX_NESTED_INITS} nested cell initialisers on one thread (MAX_NESTED_INITS)");
        };
        entry.set(Some(slot));
        self.len.set(len + 1);
    }

    /// Removes `slot`, the innermost entry that is it.
    pub(crate) fn pop(&self, slot: &S) {
        let len = self.len.get();
        if let Some(at) = self.slots[..len].iter().rposition(|e| e.get().is_some_and(|s| ptr::eq(s, slot))) {
            for i in at..len - 1 {
                self.slots[i].set(self.slots[i + 1].get());
            }
            self.slots[len - 1].set(None);
            self.len.set(len - 1);
        }
    }

    /// Returns whether this thread is initialising `slot`.
    pub(crate) fn holds(&self, slot: &S) -> bool {
        self.slots[..self.len.get()].iter().any(|e| e.get().is_some_and(|s| ptr::eq(s, slot)))
    }

    /// Calls `f` on every slot on the list.
    pub(crate) fn each(&self, mut f: impl FnMut(&'a S)) {
        self.slots[..self.len.get()].iter().filter_map(Cell::get).for_each(&mut f);
    }
}

/// Returns the value of a slot whose word was read [`DONE`] by an `Acquire` load.
///
/// # Panics
///
/// When the value is not visible: the `Release` that marks a slot done follows its publication.
fn done_value(slot: &impl Atoms) -> *mut () {
    // Relaxed: the `Acquire` load of `DONE` already ordered the publication and the value it
    // published before this load.
    let value = slot.load_value(Relaxed);
    assert!(!value.is_null(), "a cell marked done has no value: its publication was not ordered before the mark");
    value
}

/// Looks up the cell's value, running `init` when the cell is empty or stale: the value, or
/// `None` while another thread of this generation runs `init` and the waiter's deadline has
/// passed (at once, for a waiter that never waits).
///
/// `init` makes the value (a pointer to a leaked box); `discard` frees one that lost to a value
/// published first, and is given only a value `init` made that was never published.
///
/// It makes a scheduling point before it claims the cell and before it answers `None`, and
/// [`Guard`] another once `init` has ended and the cell is marked; a look that finds the value
/// makes none. Each point may unwind (a simulator ending a run): every one is made where no claim
/// is half-taken, so an unwind leaves no mark and no entry on `claims`. Right after the claim,
/// with its guard already armed, it tells the waiter `init` began; the guard tells it `init`
/// ended, after the word moves and before the wake.
///
/// # Panics
///
/// On a re-entrant look (this thread is in the cell's own `init`), naming `name`; past
/// [`MAX_NESTED_INITS`] nested claims; and whatever `init` panics with, after the guard has left
/// the cell empty again.
#[expect(unsafe_code, reason = "`discard` frees a value this call made that lost the publication")]
pub(crate) fn look<'a, S: Atoms, W: Waiter<S>>(
    slot: &'a S,
    claims: &Claims<'a, S>,
    generation: &impl Generation,
    waiter: &W,
    name: &'static str,
    init: impl FnOnce() -> *mut (),
    discard: unsafe fn(*mut ()),
) -> Option<*mut ()> {
    loop {
        // The value first: an install may have published before its done mark lands.
        let value = slot.load_value(Acquire);
        if !value.is_null() {
            return Some(value);
        }
        let state = slot.load_state(Acquire);
        if state == DONE {
            return Some(done_value(slot));
        }
        let mark = running(generation.current());
        if state == mark {
            assert!(!claims.holds(slot), "re-entrant initialisation of `{name}`: a look at a cell from inside its own initialiser");
            // Counted for as long as it may sleep; a call that never waits is never counted.
            // The word is read again after the add, in one order with it and with the mover's
            // store and its load of the count (all `SeqCst`): either this read sees the move, and
            // the call does not sleep, or the mover's load sees this thread counted, and wakes.
            // The futex's own compare then keeps that wake from being lost to the sleep.
            let woken = waiter.sleeps() && {
                let _counted = Counted::on(slot);
                slot.load_state(SeqCst) != state || waiter.wait(slot, state)
            };
            if !woken {
                let value = slot.load_value(Acquire);
                if value.is_null() {
                    waiter.point();
                    return None;
                }
                return Some(value);
            }
            continue;
        }
        // Empty, or marked by a thread of an earlier generation (one not in this child). The
        // point comes before the push and the push before the claim, so an unwind out of either
        // leaves no entry and no mark behind.
        waiter.point();
        claims.push(slot);
        if slot.swap_state(state, mark, Relaxed).is_err() {
            claims.pop(slot);
            continue;
        }
        // The guard first: a hook that unwinds then leaves the cell empty, as a panicking `init`
        // does, rather than marked with no one to end it.
        let guard = Guard {
            slot,
            claims,
            generation,
            waiter,
            value_type: name,
        };
        waiter.init_began(slot, name);
        let made = init();
        let stored = match slot.publish(made, Release, Acquire) {
            Ok(()) => made,
            Err(first) => {
                // SAFETY: `made` is `init`'s, and lost the exchange: no other thread has seen it.
                unsafe { discard(made) };
                first
            }
        };
        guard.end();
        return Some(stored);
    }
}

/// Publishes `made` unless a value is already published, marks the cell done and wakes its
/// waiters, if any are counted: the stored value, whichever it is. It never reads the word and never waits, and makes
/// one scheduling point first.
///
/// # Safety
///
/// `made` is the caller's own value, never published, that `discard` frees.
#[expect(unsafe_code, reason = "`discard` frees the caller's value when it loses the publication")]
pub(crate) unsafe fn install<S: Atoms, W: Waiter<S>>(slot: &S, waiter: &W, made: *mut (), discard: unsafe fn(*mut ())) -> *mut () {
    waiter.point();
    let stored = match slot.publish(made, Release, Acquire) {
        Ok(()) => made,
        Err(first) => {
            // SAFETY: the caller's promise: `made` is its own, and lost the exchange, so no
            // other thread has seen it.
            unsafe { discard(made) };
            first
        }
    };
    // SeqCst: the move of the word is ordered before the load of the waiter count.
    slot.store_state(DONE, SeqCst);
    wake_waiters(slot, waiter);
    stored
}

/// Moves each running mark on `claims` to generation `to`, whichever generation it was made in,
/// skipping a word that is empty or done (an install may have marked it): the fork handler's
/// step, on the child's only thread, where every running mark on the thread's own list is its
/// own.
pub(crate) fn remark<S: Atoms>(claims: &Claims<'_, S>, to: u32) {
    claims.each(|slot| {
        let state = slot.load_state(Relaxed);
        if state != EMPTY && state != DONE {
            let _ = slot.swap_state(state, running(to), Relaxed);
        }
    });
}

/// A claimed cell, armed from the claim on: its drop, by unwind out of `init` or out of the
/// waiter's `init_began`, empties the cell, leaves the list, tells the waiter `init` ended and
/// wakes the waiters, so the next look runs `init` again.
///
/// Its scheduling point comes after the cell is marked, so a point that unwinds leaves nothing
/// half-done; its drop makes none while the thread is panicking, since a second panic there
/// would abort the process.
struct Guard<'a, 'c, S: Atoms, G: Generation, W: Waiter<S>> {
    slot: &'a S,
    claims: &'c Claims<'a, S>,
    generation: &'c G,
    waiter: &'c W,
    value_type: &'static str,
}

impl<S: Atoms, G: Generation, W: Waiter<S>> Guard<'_, '_, S, G, W> {
    /// Marks the cell done unless the word has moved (an install marked it), leaves the list,
    /// tells the waiter `init` ended, wakes the waiters if any are counted, then makes its point. The mark is the
    /// current generation's: a fork inside `init` re-marked it.
    fn end(self) {
        // SeqCst: the move of the word is ordered before the load of the waiter count.
        let _ = self.slot.swap_state(running(self.generation.current()), DONE, SeqCst);
        self.claims.pop(self.slot);
        self.waiter.init_ended(self.slot, self.value_type);
        wake_waiters(self.slot, self.waiter);
        let waiter = self.waiter;
        mem::forget(self);
        waiter.point();
    }
}

impl<S: Atoms, G: Generation, W: Waiter<S>> Drop for Guard<'_, '_, S, G, W> {
    fn drop(&mut self) {
        // SeqCst: as in `end`, ordered before the load of the waiter count.
        let _ = self.slot.swap_state(running(self.generation.current()), EMPTY, SeqCst);
        self.claims.pop(self.slot);
        self.waiter.init_ended(self.slot, self.value_type);
        wake_waiters(self.slot, self.waiter);
        if !thread::panicking() {
            self.waiter.point();
        }
    }
}
