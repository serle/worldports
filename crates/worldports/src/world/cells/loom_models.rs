//! loom models of the cell steps, the `cached_cell` and `fork_in_init` properties under the C++
//! memory model: one value, `init` once per generation, an install that always answers, `None`
//! only while another thread runs `init` or at a deadline, a waiter that takes over from a
//! panicking `init`, and the fork handler's re-mark; and the store's inserts into one bucket, whose
//! entries and buckets are published by their exchanges. Run with
//! `RUSTFLAGS="--cfg worldports_loom" cargo test -p worldports --lib --release loom_models`.

#![expect(unsafe_code, reason = "the models read the values their inits published, through raw pointers")]

use core::{
    ptr,
    sync::atomic::Ordering::{self, Relaxed, Release, SeqCst},
};
use std::{
    boxed::Box,
    panic::{AssertUnwindSafe, catch_unwind},
    vec::Vec,
};

use loom::{
    cell::UnsafeCell,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, fence},
    },
    thread,
};

use super::{
    slot::{self, Atoms, Claims, DONE, EMPTY, Generation, Waiter, running},
    store::Store,
};

/// One cell's slot over loom's atomics, with the futex's queue beside it.
#[derive(Default)]
struct Slot {
    state: AtomicU32,
    waiters: AtomicU32,
    /// How many wakes the steps made.
    wakes: AtomicUsize,
    value: AtomicPtr<()>,
    sleep: Mutex<Queue>,
    woken: Condvar,
}

/// The futex's queue: sleepers, and wakes granted to them and not yet taken. A sleeper with no
/// deadline wakes only by a granted wake, so a lost wake leaves it asleep and loom reports it.
#[derive(Default)]
struct Queue {
    sleepers: u32,
    granted: u32,
}

impl Atoms for Slot {
    fn load_state(&self, order: Ordering) -> u32 {
        self.state.load(order)
    }
    fn swap_state(&self, current: u32, new: u32, success: Ordering) -> Result<u32, u32> {
        self.state.compare_exchange(current, new, success, Relaxed)
    }
    fn store_state(&self, v: u32, order: Ordering) {
        self.state.store(v, order);
    }
    fn load_value(&self, order: Ordering) -> *mut () {
        self.value.load(order)
    }
    fn publish(&self, new: *mut (), success: Ordering, failure: Ordering) -> Result<(), *mut ()> {
        self.value.compare_exchange(ptr::null_mut(), new, success, failure).map(drop)
    }
    // The count's orderings are the real slot's. loom orders a `SeqCst` operation as `AcqRel`
    // only, so the one total order the real operations have (the add before the waiter's read of
    // the word, the mover's store before its load of the count) is stated by a fence on each
    // side: the order itself is what the `cached_cell` TLA+ model checks.
    fn add_waiter(&self) {
        self.waiters.fetch_add(1, SeqCst);
        fence(SeqCst);
    }
    fn remove_waiter(&self) {
        self.waiters.fetch_sub(1, Release);
    }
    fn has_waiters(&self) -> bool {
        fence(SeqCst);
        self.waiters.load(SeqCst) != 0
    }
}

/// A deadline a thread of the model fires.
#[derive(Default)]
struct Deadline(AtomicBool);

/// How one call waits.
#[derive(Clone, Copy)]
enum Futex<'a> {
    /// Never: `cached`.
    Never,
    /// Until a wake: `cached_by` to a deadline no clock reaches.
    Forever,
    /// Until a wake or the deadline fires: `cached_by`.
    By(&'a Deadline),
}

impl Futex<'_> {
    fn passed(self) -> bool {
        matches!(self, Futex::By(d) if d.0.load(SeqCst))
    }
}

impl Waiter<Slot> for Futex<'_> {
    fn sleeps(&self) -> bool {
        !matches!(self, Futex::Never)
    }
    fn wait(&self, slot: &Slot, seen: u32) -> bool {
        if matches!(self, Futex::Never) {
            return false;
        }
        let mut q = slot.sleep.lock().expect("no model thread panics holding it");
        if slot.state.load(SeqCst) != seen || self.passed() {
            return !self.passed();
        }
        q.sleepers += 1;
        loop {
            if q.granted > 0 {
                q.granted -= 1;
                q.sleepers -= 1;
                return true;
            }
            if self.passed() {
                q.sleepers -= 1;
                return false;
            }
            q = slot.woken.wait(q).expect("no model thread panics holding it");
        }
    }

    fn wake(&self, slot: &Slot) {
        slot.wakes.fetch_add(1, SeqCst);
        let mut q = slot.sleep.lock().expect("no model thread panics holding it");
        q.granted = q.sleepers;
        slot.woken.notify_all();
    }
    // loom chooses its own switches at every atomic step; a simulator's point adds none.
    fn point(&self) {}
    // The hooks touch no atomic, so they add no step to a model.
    fn init_began(&self, _slot: &Slot, _value_type: &'static str) {}
    fn init_ended(&self, _slot: &Slot, _value_type: &'static str) {}
}

/// Fires `deadline`, waking the sleepers on `slot`.
fn fire(deadline: &Deadline, slot: &Slot) {
    deadline.0.store(true, SeqCst);
    let _held = slot.sleep.lock().expect("no model thread panics holding it");
    slot.woken.notify_all();
}

/// The model's fork generation.
struct Gen(AtomicU32);

impl Generation for Gen {
    fn current(&self) -> u32 {
        self.0.load(Relaxed)
    }
}

/// What every thread of a model shares: the slot, the generation, and how many inits ran.
struct Shared {
    slot: Slot,
    generation: Gen,
    inits: AtomicUsize,
}

fn shared(generation: u32) -> Arc<Shared> {
    Arc::new(Shared {
        slot: Slot::default(),
        generation: Gen(AtomicU32::new(generation)),
        inits: AtomicUsize::new(0),
    })
}

/// Makes a value written as plain memory, so a read without the publication's ordering is a
/// causality violation loom reports.
fn make(v: u32) -> *mut () {
    let cell = Box::new(UnsafeCell::new(0_u32));
    cell.with_mut(|p| {
        // SAFETY: the box is this thread's alone until it is published.
        unsafe { *p = v };
    });
    Box::into_raw(cell).cast()
}

/// Reads a value the steps answered.
///
/// # Safety
///
/// `value` is a value a model published: a leaked `UnsafeCell<u32>` from `make`.
unsafe fn read(value: *mut ()) -> u32 {
    // SAFETY: the caller's promise.
    let cell = unsafe { &*value.cast_const().cast::<UnsafeCell<u32>>() };
    // SAFETY: written once before publication, never again.
    cell.with(|p| unsafe { *p })
}

/// Frees a value that lost the publication.
///
/// # Safety
///
/// `value` is a box from `make` that lost the exchange: no other thread saw it.
unsafe fn discard(value: *mut ()) {
    // SAFETY: the caller's promise.
    drop(unsafe { Box::from_raw(value.cast::<UnsafeCell<u32>>()) });
}

/// A look by this thread with its own list: the value it answers, read.
fn look(s: &Shared, waiter: &Futex<'_>, v: u32) -> Option<u32> {
    let claims = Claims::new();
    slot::look(
        &s.slot,
        &claims,
        &s.generation,
        waiter,
        "u32",
        || {
            s.inits.fetch_add(1, SeqCst);
            make(v)
        },
        discard,
    )
    // SAFETY: every value a model publishes is from `make`.
    .map(|v| unsafe { read(v) })
}

/// Two threads waiting for one cell: both answer the one published value, read whole, and
/// `init` ran once (`OneValue`, `InitRunsOncePerGen`, `WaiterEnds`).
#[test]
fn waiters_agree_on_one_value_and_init_runs_once() {
    loom::model(|| {
        let s = shared(1);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Forever, 1));
        let mine = look(&s, &Futex::Forever, 2);
        let theirs = t.join().expect("no model thread panics");
        assert!(mine.is_some() && mine == theirs, "{mine:?} {theirs:?}");
        assert_eq!(s.inits.load(SeqCst), 1);
    });
}

/// A thread that waits is counted only while it may sleep: whichever thread runs `init` wakes
/// the other if it slept (a sleeper with no deadline wakes only by a wake, so a move of the word
/// that read the count too early leaves it asleep and loom reports it), and the count is zero
/// once both calls have ended (`SleeperHasWaker`, `CountExact`).
#[test]
fn a_waiter_is_counted_while_it_may_sleep_and_woken() {
    loom::model(|| {
        let s = shared(1);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Forever, 1));
        let mine = look(&s, &Futex::Forever, 2);
        let theirs = t.join().expect("no model thread panics");
        assert!(mine.is_some() && mine == theirs, "{mine:?} {theirs:?}");
        assert!(!s.slot.has_waiters(), "a wait that ended is off the count");
        assert!(s.slot.wakes.load(SeqCst) <= 1, "one move of the word, at most one wake");
    });
}

/// An initialisation no thread waits for makes no wake: alone, and beside a look that never
/// waits, which is never counted.
#[test]
fn an_init_no_thread_waits_for_makes_no_wake() {
    loom::model(|| {
        let s = shared(1);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Never, 1));
        let mine = look(&s, &Futex::Never, 2);
        let theirs = t.join().expect("no model thread panics");
        assert!(mine.is_some() || theirs.is_some(), "one of the two ran `init`");
        assert_eq!(s.slot.wakes.load(SeqCst), 0);
        assert!(!s.slot.has_waiters());
    });
}

/// An install beside a thread waiting for another's `init`: the install's move of the word
/// wakes the waiter, which answers the installed value or the initialiser's, the one published
/// first (`SleeperHasWaker` for the install's wake).
#[test]
fn an_install_wakes_a_counted_waiter() {
    loom::model(|| {
        let s = shared(1);
        // This thread's claim, as an `init` that has not ended: the waiter sleeps on its mark.
        assert!(s.slot.swap_state(EMPTY, running(1), SeqCst).is_ok());
        let other = Arc::clone(&s);
        let waiter = thread::spawn(move || look(&other, &Futex::Forever, 1));
        // SAFETY: the value is this thread's own, from `make`, never published before.
        let stored = unsafe { slot::install(&s.slot, &Futex::Forever, make(7), discard) };
        // SAFETY: a value a model published.
        assert_eq!(unsafe { read(stored) }, 7);
        assert_eq!(waiter.join().expect("no model thread panics"), Some(7));
        assert!(!s.slot.has_waiters());
    });
}

/// A look that never waits answers `None` only while the other thread is in `init`, and a
/// value it answers is read whole (`LookNoneOnlyWhileRunning`, `OneValue`).
#[test]
fn a_look_answers_none_only_while_another_runs_init() {
    loom::model(|| {
        let s = shared(1);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Forever, 1));
        let mine = look(&s, &Futex::Never, 2);
        let theirs = t.join().expect("no model thread panics");
        match mine {
            Some(v) => assert_eq!(Some(v), theirs),
            None => assert_eq!(theirs, Some(1), "`None` only while the other thread ran `init`"),
        }
        assert_eq!(s.inits.load(SeqCst), 1);
    });
}

/// An install beside an `init`: it answers at once, and both answer one value, read whole, the
/// loser's own value dropped (`InstallAlwaysAnswers`, `OneValue`).
#[test]
fn an_install_answers_beside_an_init() {
    loom::model(|| {
        let s = shared(1);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Forever, 1));
        // SAFETY: the box from `make` is this thread's own, never published.
        let stored = unsafe { slot::install(&s.slot, &Futex::Never, make(2), discard) };
        // SAFETY: every value a model publishes is from `make`.
        let installed = unsafe { read(stored) };
        let theirs = t.join().expect("no model thread panics");
        assert_eq!(Some(installed), theirs);
        assert_eq!(s.slot.state.load(SeqCst), DONE, "an install marks the cell done");
    });
}

/// A look that reads the pointer before the value is published and the word after it is marked
/// done finds the value: the done mark is ordered after the publication, by an `init`'s end and
/// by an install.
#[test]
fn a_done_word_orders_its_value() {
    for by_install in [false, true] {
        loom::model(move || {
            let s = shared(1);
            let other = Arc::clone(&s);
            let t = thread::spawn(move || {
                if by_install {
                    // SAFETY: the box from `make` is this thread's own, never published.
                    let _ = unsafe { slot::install(&other.slot, &Futex::Never, make(1), discard) };
                } else {
                    let _ = look(&other, &Futex::Never, 1);
                }
            });
            if let Some(v) = look(&s, &Futex::Never, 2) {
                assert!(v == 1 || v == 2);
            }
            t.join().expect("no model thread panics");
        });
    }
}

/// An `init` that panics: its guard empties the cell and wakes the waiter, which runs `init`
/// itself (`WaiterEnds`, and no mark is left behind).
#[test]
fn a_waiter_takes_over_from_a_panicking_init() {
    loom::model(|| {
        let s = shared(1);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || {
            let claims = Claims::new();
            catch_unwind(AssertUnwindSafe(|| {
                slot::look(&other.slot, &claims, &other.generation, &Futex::Forever, "u32", || panic!("init fails"), discard)
            }))
            // SAFETY: every value a model publishes is from `make`.
            .map(|v| v.map(|v| unsafe { read(v) }))
        });
        let mine = look(&s, &Futex::Forever, 2);
        let theirs = t.join().expect("no model thread panics");
        assert_eq!(mine, Some(2), "the waiter ends with its own value");
        assert!(matches!(theirs, Err(_) | Ok(Some(2))), "{theirs:?}");
        assert_eq!(s.slot.state.load(SeqCst), DONE);
    });
}

/// A `cached_by` whose deadline fires while another thread runs `init` answers `None` only once
/// the deadline has passed (`ByNoneOnlyAtDeadline`).
#[test]
fn a_wait_answers_none_only_at_its_deadline() {
    loom::model(|| {
        let s = shared(1);
        let deadline = Arc::new(Deadline::default());
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Forever, 1));
        let (fs, fd) = (Arc::clone(&s), Arc::clone(&deadline));
        let firer = thread::spawn(move || fire(&fd, &fs.slot));
        let mine = look(&s, &Futex::By(&deadline), 2);
        if mine.is_none() {
            assert!(deadline.0.load(SeqCst), "`None` before the deadline");
        }
        assert!(t.join().expect("no model thread panics").is_some());
        firer.join().expect("no model thread panics");
    });
}

/// A fork inside `init`: the handler moves the generation and re-marks the forking thread's
/// claim, so a thread the child starts answers `None` while the forking thread is in `init`, and
/// the value once it ends (`fork_in_init`'s `InitRunsOncePerGen`).
#[test]
fn a_fork_inside_init_keeps_the_claim_its_own() {
    loom::model(|| {
        let s = shared(1);
        let claims = Claims::new();
        let child = Arc::clone(&s);
        let answer = slot::look(
            &s.slot,
            &claims,
            &s.generation,
            &Futex::Forever,
            "u32",
            || {
                s.generation.0.store(2, Relaxed);
                slot::remark(&claims, 2);
                let looked = thread::spawn(move || look(&child, &Futex::Never, 2)).join().expect("no model thread panics");
                assert_eq!(looked, None, "the child's thread sees the forking thread's claim");
                make(1)
            },
            discard,
        );
        // SAFETY: every value a model publishes is from `make`.
        assert_eq!(answer.map(|v| unsafe { read(v) }), Some(1));
        assert_eq!(s.slot.state.load(SeqCst), DONE);
    });
}

/// A mark left by a thread the child does not have reads as empty there: of two of the child's
/// threads, one runs `init` and both answer its value (`NoStuckAfterFork`).
#[test]
fn a_mark_from_the_parent_reads_empty_in_the_child() {
    loom::model(|| {
        let s = shared(2);
        s.slot.state.store(running(1), SeqCst);
        let other = Arc::clone(&s);
        let t = thread::spawn(move || look(&other, &Futex::Forever, 1));
        let mine = look(&s, &Futex::Forever, 2);
        let theirs = t.join().expect("no model thread panics");
        assert!(mine.is_some() && mine == theirs);
        assert_eq!(s.inits.load(SeqCst), 1);
    });
}

/// The re-mark skips a word an install inside the same `init` already marked done
/// (`DoneStays`), and a value it published is the answer.
#[test]
fn a_remark_skips_a_done_word() {
    loom::model(|| {
        let s = shared(1);
        let claims = Claims::new();
        let answer = slot::look(
            &s.slot,
            &claims,
            &s.generation,
            &Futex::Never,
            "u32",
            || {
                // SAFETY: the box from `make` is this thread's own, never published.
                let _ = unsafe { slot::install(&s.slot, &Futex::Never, make(5), discard) };
                s.generation.0.store(2, Relaxed);
                slot::remark(&claims, 2);
                assert_eq!(s.slot.state.load(SeqCst), DONE);
                make(1)
            },
            discard,
        );
        // SAFETY: every value a model publishes is from `make`.
        assert_eq!(answer.map(|v| unsafe { read(v) }), Some(5));
        let mut all = Vec::new();
        claims.each(|slot| all.push(ptr::from_ref(slot)));
        assert!(all.is_empty(), "the list is empty once `init` ends");
        assert_ne!(s.slot.state.load(SeqCst), EMPTY);
    });
}

/// Two cells' addresses that fall in one bucket of a store.
const ONE_BUCKET: [usize; 2] = [0x8, 0x800];

/// Returns the address of the slot a fresh store's `key` holds.
fn slot_at(store: &'static Store, key: usize) -> usize {
    ptr::from_ref(store.slot::<u32>(key)).addr()
}

/// Two threads add different cells to one bucket of a store that has no buckets yet: neither
/// insert is lost, the two slots differ, and each is found again.
#[test]
fn inserts_into_one_bucket_keep_every_cell() {
    loom::model(|| {
        let store: &'static Store = Box::leak(Box::new(Store::new()));
        let t = thread::spawn(move || slot_at(store, ONE_BUCKET[1]));
        let mine = slot_at(store, ONE_BUCKET[0]);
        let theirs = t.join().expect("no model thread panics");
        assert_ne!(mine, theirs, "two cells, two slots");
        assert_eq!((slot_at(store, ONE_BUCKET[0]), slot_at(store, ONE_BUCKET[1])), (mine, theirs), "no insert lost");
    });
}

/// Two threads add the same cell: both answer one slot, and the loser's entry is freed unseen.
#[test]
fn racing_inserts_of_one_cell_answer_one_slot() {
    loom::model(|| {
        let store: &'static Store = Box::leak(Box::new(Store::new()));
        let t = thread::spawn(move || slot_at(store, ONE_BUCKET[0]));
        let mine = slot_at(store, ONE_BUCKET[0]);
        let theirs = t.join().expect("no model thread panics");
        assert_eq!(mine, theirs, "one cell, one slot");
        assert_eq!(slot_at(store, ONE_BUCKET[0]), mine);
    });
}
