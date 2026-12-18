//! Unit tests of the cells over the stand-in `Os` (whose futex never sleeps) and over a futex
//! emulated with std's condition variable, so they run under Miri. The tests that move the fork
//! generation hold the lock exclusively, since a move makes every other test's claim stale.

#![expect(unsafe_code, reason = "the tests stand for a forked child's only thread, and read the values their own inits made")]

use core::{
    cell::RefCell,
    hash::{Hash, Hasher},
    mem, ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::SeqCst},
    time::Duration,
};
use std::{
    boxed::Box,
    format,
    hash::DefaultHasher,
    panic::{AssertUnwindSafe, catch_unwind},
    string::String,
    sync::{Condvar, Mutex, PoisonError, RwLock, RwLockReadGuard, mpsc},
    thread, thread_local,
    vec::Vec,
};

use super::{
    CellScope, Cells, MAX_NESTED_INITS, PerProcess, PerWorld, WorldCell, enter_forked_child,
    fork::{CLAIMS, ProcessGeneration, enter_child, wipe_page},
    slot::{self, DONE, EMPTY, Generation, Slot, Waiter, running},
    store::Store,
};
use crate::{NoOs, Scheduler, Timestamp, set_scheduler};

/// Held shared by every test, and exclusively by a test that moves the fork generation.
static GENERATION: RwLock<()> = RwLock::new(());

pub(super) fn shared() -> RwLockReadGuard<'static, ()> {
    GENERATION.read().unwrap_or_else(PoisonError::into_inner)
}

/// Every cell and slot the tests leak, as a program's statics would be, kept reachable from a
/// static so Miri's leak check finds none: a value a slot holds is reachable through its slot.
static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// A pointer to a leaked allocation.
struct Kept(#[expect(dead_code, reason = "held only to keep the allocation reachable")] *const ());

// SAFETY: only ever stored, never read or dereferenced.
unsafe impl Send for Kept {}

/// Keeps `leaked` reachable for the rest of the run.
fn kept<T>(leaked: &'static T) -> &'static T {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner).push(Kept(ptr::from_ref(leaked).cast()));
    leaked
}

/// A fresh cell, so no test sees another's value.
pub(super) fn fresh<T>() -> &'static WorldCell<T> {
    kept(Box::leak(Box::new(WorldCell::new())))
}

/// A look through the stand-in `Os`, which never waits.
fn cached<S: CellScope, T: Send + Sync + 'static>(cells: Cells<S>, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T> {
    cells.look(|| &NoOs, cell, None, init)
}

/// The panic message of `f`, which must panic.
fn panic_of(f: impl FnOnce()) -> String {
    let payload = catch_unwind(AssertUnwindSafe(f)).expect_err("the call panics");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).into()))
        .unwrap_or_default()
}

/// Counts the values of its kind dropped.
struct Counted(u32, &'static AtomicUsize);

impl Drop for Counted {
    fn drop(&mut self) {
        self.1.fetch_add(1, SeqCst);
    }
}

#[test]
fn each_scope_keeps_its_own_value_and_a_copy_is_the_same_world() {
    let _g = shared();
    let cell = fresh::<u32>();
    let (a, b) = (Cells::new(), Cells::new());
    assert_eq!(cached(a, cell, || 1), Some(&1));
    assert_eq!(cached(b, cell, || 2), Some(&2));
    let copy = a;
    assert!(ptr::eq(cached(copy, cell, || 3).expect("done"), cached(a, cell, || 4).expect("done")));
    assert_eq!(cached(Cells::PROCESS, cell, || 5), Some(&5));
    assert_eq!(Cells::PROCESS.put(&NoOs, cell, 6), &5, "an install after the value answers the value");
    assert_eq!(a.put(&NoOs, fresh::<u32>(), 7), &7);
}

#[test]
fn a_worlds_store_keeps_many_cells_apart() {
    let _g = shared();
    let cells = Cells::new();
    let n = if cfg!(miri) { 40 } else { 2_000 };
    let all: Vec<&'static WorldCell<usize>> = (0..n).map(|_| fresh()).collect();
    for (i, cell) in all.iter().enumerate() {
        assert_eq!(cached(cells, cell, || i), Some(&i));
    }
    for (i, cell) in all.iter().enumerate() {
        assert_eq!(cached(cells, cell, || usize::MAX), Some(&i));
    }
}

#[test]
fn a_slot_asked_for_another_type_panics() {
    let store: &'static Store = kept(Box::leak(Box::new(Store::new())));
    let _ = store.slot::<u32>(0x1000);
    let message = panic_of(|| {
        let _ = store.slot::<u64>(0x1000);
    });
    assert!(message.contains("u32") && message.contains("u64"), "{message}");
}

#[test]
fn racing_looks_run_init_once_and_agree() {
    let _g = shared();
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    for cells in [None, Some(Cells::new())] {
        RUNS.store(0, SeqCst);
        let cell = fresh::<usize>();
        let seen: Vec<usize> = thread::scope(|s| {
            let hs: Vec<_> = (0..3)
                .map(|i| {
                    s.spawn(move || {
                        loop {
                            let init = || {
                                RUNS.fetch_add(1, SeqCst);
                                i
                            };
                            let got = cells.map_or_else(|| cached(Cells::PROCESS, cell, init), |c| cached(c, cell, init));
                            if let Some(v) = got {
                                break *v;
                            }
                            thread::yield_now();
                        }
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().expect("a looking thread")).collect()
        });
        assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
        assert_eq!(RUNS.load(SeqCst), 1);
    }
}

#[test]
fn racing_inserts_into_one_bucket_keep_every_cell() {
    // Two cells' addresses in one bucket, and one of them again, each on fresh stores: a first
    // look makes the buckets, so the threads race to publish them too.
    for keys in [[0x8, 0x800, 0x8], [0x8, 0x8, 0x800]].repeat(4) {
        let store: &'static Store = kept(Box::leak(Box::new(Store::new())));
        let slots: Vec<usize> = thread::scope(|s| {
            let hs: Vec<_> = keys.iter().map(|&key| s.spawn(move || ptr::from_ref(store.slot::<u32>(key)).addr())).collect();
            hs.into_iter().map(|h| h.join().expect("an inserting thread")).collect()
        });
        let again: Vec<usize> = keys.iter().map(|&key| ptr::from_ref(store.slot::<u32>(key)).addr()).collect();
        assert_eq!(slots, again, "no insert lost");
        let same = |a: usize, b: usize| (keys[a] == keys[b]) == (slots[a] == slots[b]);
        assert!(same(0, 1) && same(0, 2) && same(1, 2), "one slot per cell: {slots:?}");
    }
}

#[test]
fn a_look_answers_none_while_another_thread_runs_init_and_an_install_wins() {
    let _g = shared();
    static DROPPED: AtomicUsize = AtomicUsize::new(0);
    let cell = fresh::<Counted>();
    let cells = Cells::new();
    let (started, init_started) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let a = thread::spawn(move || {
        cached(cells, cell, || {
            started.send(()).expect("the test waits");
            released.recv().expect("the test releases");
            Counted(1, &DROPPED)
        })
        .map(|c| c.0)
    });
    init_started.recv().expect("init started");
    assert!(cached(cells, cell, || Counted(2, &DROPPED)).is_none(), "another thread is in init");
    assert_eq!(DROPPED.load(SeqCst), 0, "a look that answers `None` runs no init");
    assert_eq!(cells.put(&NoOs, cell, Counted(3, &DROPPED)).0, 3, "install answers at once");
    release.send(()).expect("a waits");
    assert_eq!(a.join().expect("a"), Some(3), "the initialiser answers the installed value");
    assert_eq!(DROPPED.load(SeqCst), 1, "the initialiser's value is dropped");
}

#[test]
fn a_reentrant_look_panics_naming_the_type_and_leaves_the_cell_empty() {
    let _g = shared();
    struct OrderBook;
    let cell = fresh::<OrderBook>();
    for cells in [Cells::new(), Cells::new()] {
        let message = panic_of(|| {
            let _ = cached(cells, cell, || {
                let _ = cached(cells, cell, || OrderBook);
                OrderBook
            });
        });
        assert!(message.contains("re-entrant initialisation") && message.contains("OrderBook"), "{message}");
        assert!(cached(cells, cell, || OrderBook).is_some(), "the next look runs init");
    }
    let by = panic_of(|| {
        let _ = Cells::PROCESS.look(
            || &NoOs,
            cell,
            None,
            || {
                let _ = Cells::PROCESS.look(|| &NoOs, cell, Some(Timestamp::MAX), || OrderBook);
                OrderBook
            },
        );
    });
    assert!(by.contains("re-entrant initialisation"), "{by}");
    CLAIMS.with(|c| assert!(!c.holds(&cell.slot)));
}

#[test]
fn a_nested_install_wins_over_its_outer_init() {
    let _g = shared();
    static DROPPED: AtomicUsize = AtomicUsize::new(0);
    let cell = fresh::<Counted>();
    let cells = Cells::new();
    let got = cached(cells, cell, || {
        assert_eq!(cells.put(&NoOs, cell, Counted(9, &DROPPED)).0, 9);
        Counted(1, &DROPPED)
    });
    assert_eq!(got.map(|c| c.0), Some(9));
    assert_eq!(DROPPED.load(SeqCst), 1);
}

#[test]
fn a_panicking_init_leaves_the_cell_empty() {
    let _g = shared();
    let cell = fresh::<u32>();
    let message = panic_of(|| {
        let _ = cached(Cells::PROCESS, cell, || panic!("no SPX quote"));
    });
    assert!(message.contains("no SPX quote"));
    assert_eq!(cell.slot.state.load(SeqCst), EMPTY);
    assert_eq!(cached(Cells::PROCESS, cell, || 4), Some(&4));
}

/// Looks up each cell inside the previous one's `init`.
fn nest(all: &[&'static WorldCell<u32>]) -> u32 {
    let Some((first, rest)) = all.split_first() else { return 0 };
    *cached(Cells::PROCESS, first, || nest(rest)).expect("one thread")
}

#[test]
fn nesting_past_the_limit_panics_before_any_mark() {
    let _g = shared();
    let all: Vec<&'static WorldCell<u32>> = (0..=MAX_NESTED_INITS).map(|_| fresh()).collect();
    let message = panic_of(|| {
        let _ = nest(&all);
    });
    assert!(message.contains("MAX_NESTED_INITS"), "{message}");
    assert!(all.iter().all(|c| c.slot.state.load(SeqCst) == EMPTY), "no mark is left");
    assert_eq!(nest(&all[1..]), 0);
}

/// Runs its closure when the thread's locals are destroyed.
struct OnExit(RefCell<Option<Box<dyn FnOnce()>>>);

impl Drop for OnExit {
    fn drop(&mut self) {
        if let Some(f) = self.0.borrow_mut().take() {
            f();
        }
    }
}

thread_local! {
    static ON_EXIT: OnExit = const { OnExit(RefCell::new(None)) };
}

#[test]
fn a_look_from_a_thread_local_destructor_answers() {
    let _g = shared();
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    let cell = fresh::<usize>();
    thread::spawn(move || {
        ON_EXIT.with(|e| *e.0.borrow_mut() = Some(Box::new(move || SEEN.store(*cached(Cells::PROCESS, cell, || 7).expect("one thread"), SeqCst))));
        let _ = cached(Cells::PROCESS, fresh::<u8>(), || 1);
    })
    .join()
    .expect("the thread");
    assert_eq!(SEEN.load(SeqCst), 7);
    assert_eq!(cell.slot.state.load(SeqCst), DONE);
}

#[test]
fn a_mark_from_before_a_fork_is_claimed_in_the_child() {
    let _g = GENERATION.write().unwrap_or_else(PoisonError::into_inner);
    let cell = fresh::<u32>();
    cell.slot.state.store(running(ProcessGeneration.current()), SeqCst);
    assert_eq!(cached(Cells::PROCESS, cell, || 1), None, "another thread's mark, this generation");
    wipe_page();
    // SAFETY: the test stands for a child's only thread: it holds every other test out.
    unsafe { enter_forked_child() };
    assert_eq!(cached(Cells::PROCESS, cell, || 2), Some(&2), "the parent's other thread is not in the child");
}

#[test]
fn the_forking_threads_claim_stays_its_own() {
    let _g = GENERATION.write().unwrap_or_else(PoisonError::into_inner);
    let cell = fresh::<u32>();
    let cells = Cells::new();
    let got = cached(cells, cell, || {
        wipe_page();
        // SAFETY: the test stands for a child's only thread: it holds every other test out.
        unsafe { enter_forked_child() };
        let other = thread::spawn(move || cached(cells, cell, || 2).copied()).join().expect("the child's thread");
        assert_eq!(other, None, "the forking thread's claim is re-marked as the child's");
        1
    });
    assert_eq!(got, Some(&1));
}

#[test]
fn a_remark_skips_a_word_an_install_marked_done() {
    let _g = GENERATION.write().unwrap_or_else(PoisonError::into_inner);
    let cell = fresh::<u32>();
    let got = cached(Cells::PROCESS, cell, || {
        let _ = Cells::PROCESS.put(&NoOs, cell, 5);
        wipe_page();
        // SAFETY: the test stands for a child's only thread: it holds every other test out.
        unsafe { enter_forked_child() };
        assert_eq!(cell.slot.state.load(SeqCst), DONE, "the re-mark left the done word");
        1
    });
    assert_eq!(got, Some(&5));
}

#[test]
fn the_handler_remarks_a_claim_whatever_generation_a_look_drew_first() {
    let _g = GENERATION.write().unwrap_or_else(PoisonError::into_inner);
    let cell = fresh::<u32>();
    let got = cached(Cells::PROCESS, cell, || {
        wipe_page();
        // Another library's child handler, run before this one, looks at a cell: the wiped page
        // draws a fresh generation before the handler moves it again.
        let _ = ProcessGeneration.current();
        enter_child();
        assert_eq!(cell.slot.state.load(SeqCst), running(ProcessGeneration.current()), "the forking thread's claim is the child's");
        1
    });
    assert_eq!(got, Some(&1));
    assert_eq!(cell.slot.state.load(SeqCst), DONE);
}

/// A futex emulated with std's condition variable, with no deadline.
struct Emulated(Mutex<()>, Condvar);

impl Waiter<Slot> for Emulated {
    fn sleeps(&self) -> bool {
        true
    }
    fn wait(&self, slot: &Slot, seen: u32) -> bool {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.state.load(SeqCst) == seen {
            drop(self.1.wait_timeout(held, Duration::from_millis(5)).unwrap_or_else(PoisonError::into_inner));
        }
        true
    }
    fn wake(&self, _slot: &Slot) {
        let _held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        self.1.notify_all();
    }
    fn point(&self) {}
    fn init_began(&self, _slot: &Slot, _value_type: &'static str) {}
    fn init_ended(&self, _slot: &Slot, _value_type: &'static str) {}
}

#[test]
fn a_waiter_takes_over_from_an_init_that_panicked() {
    let _g = shared();
    let slot: &'static Slot = kept(Box::leak(Box::new(Slot::new())));
    let futex: &'static Emulated = kept(Box::leak(Box::new(Emulated(Mutex::new(()), Condvar::new()))));
    let (started, init_started) = mpsc::channel();
    let a = thread::spawn(move || {
        catch_unwind(AssertUnwindSafe(|| {
            CLAIMS.with(|claims| {
                slot::look(
                    slot,
                    claims,
                    &ProcessGeneration,
                    futex,
                    "u32",
                    || {
                        started.send(()).expect("the test waits");
                        thread::sleep(Duration::from_millis(20));
                        panic!("init fails")
                    },
                    drop,
                )
            })
        }))
        .is_err()
    });
    init_started.recv().expect("init started");
    let b = CLAIMS.with(|claims| slot::look(slot, claims, &ProcessGeneration, futex, "u32", || ptr::from_mut(Box::leak(Box::new(2_u32))).cast(), drop));
    assert!(a.join().expect("a"), "a's init panicked");
    let b = b.map(|p| p.cast_const().cast::<u32>());
    assert_eq!(b.map(|p| p.is_aligned()), Some(true), "the waiter ran init after the reset");
    // SAFETY: the value is the leaked `u32` this test's own init made.
    assert_eq!(b.map(|p| unsafe { *p }), Some(2));
}

/// A futex whose wait the deadline ends just as another thread's `init` publishes `value`: the
/// publication lands, its wake is lost to the timeout, and the wait answers "deadline".
struct PublishedAsItTimesOut(*mut ());

impl Waiter<Slot> for PublishedAsItTimesOut {
    fn sleeps(&self) -> bool {
        true
    }
    fn wait(&self, slot: &Slot, _seen: u32) -> bool {
        slot.value.store(self.0, SeqCst);
        false
    }
    fn wake(&self, _slot: &Slot) {}
    fn point(&self) {}
    fn init_began(&self, _slot: &Slot, _value_type: &'static str) {}
    fn init_ended(&self, _slot: &Slot, _value_type: &'static str) {}
}

#[test]
fn a_waiter_whose_deadline_passes_as_the_value_lands_answers_the_value() {
    let _g = shared();
    let slot: &'static Slot = kept(Box::leak(Box::new(Slot::new())));
    slot.state.store(running(ProcessGeneration.current()), SeqCst);
    let value: *mut () = ptr::from_ref(kept(Box::leak(Box::new(5912_u32)))).cast_mut().cast();
    let got = CLAIMS.with(|claims| {
        slot::look(
            slot,
            claims,
            &ProcessGeneration,
            &PublishedAsItTimesOut(value),
            "u32",
            || unreachable!("another thread runs init"),
            drop,
        )
    });
    assert_eq!(got, Some(value), "the value published by the deadline, not `None`");
}

#[test]
fn cells_describe_and_compare_by_world() {
    let hash = |c: Cells<PerWorld>| {
        let mut h = DefaultHasher::new();
        c.hash(&mut h);
        h.finish()
    };
    let a = Cells::new();
    let copy = a;
    assert_eq!((a, hash(a)), (copy, hash(copy)));
    assert_ne!(a, Cells::new(), "two worlds are two stores");
    assert!(format!("{a:?}").starts_with("Cells(world "));
    assert_eq!(format!("{:?}", Cells::<PerProcess>::PROCESS), "Cells::PROCESS");
    assert_eq!(Cells::<PerProcess>::PROCESS, Cells::PROCESS);
    assert_eq!(format!("{:?}", WorldCell::<u32>::new()), "WorldCell<u32>");
}

/// What a scheduler saw at each point of its thread: the watched slot's state word, and whether
/// its value was published yet.
struct Recorder {
    watched: AtomicPtr<Slot>,
    seen: Mutex<Vec<(u32, bool)>>,
}

impl Recorder {
    const fn new() -> Self {
        Self {
            watched: AtomicPtr::new(ptr::null_mut()),
            seen: Mutex::new(Vec::new()),
        }
    }

    /// Installs this recorder on the calling thread, watching `slot`, with an empty record.
    fn watch(&'static self, slot: &'static Slot) {
        self.watched.store(ptr::from_ref(slot).cast_mut(), SeqCst);
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clear();
        let _ = set_scheduler(Some(self));
    }

    /// Returns what the points saw, emptying the record.
    fn take(&self) -> Vec<(u32, bool)> {
        mem::take(&mut *self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Scheduler for Recorder {
    fn point(&self) {
        // SAFETY: the watched slot is a leaked cell's, live for the rest of the run.
        let slot = unsafe { &*self.watched.load(SeqCst) };
        let at = (slot.state.load(SeqCst), slot.value.load(SeqCst).is_null());
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).push(at);
    }
    fn block(&self, _: Timestamp, ready: &dyn Fn() -> bool) {
        while !ready() {
            thread::yield_now();
        }
    }
    fn advanced(&self, _: Timestamp) {}
}

#[test]
fn a_look_makes_a_point_before_its_claim_and_after_the_end_of_init_and_none_on_the_done_read() {
    let _g = shared();
    static SEEN: Recorder = Recorder::new();
    let cell = fresh::<u32>();
    SEEN.watch(&cell.slot);
    assert_eq!(cached(Cells::PROCESS, cell, || 1), Some(&1));
    assert_eq!(SEEN.take(), [(EMPTY, true), (DONE, false)], "the claim's point, then the end's, after the done mark");
    assert_eq!(cached(Cells::PROCESS, cell, || 2), Some(&1));
    assert_eq!(SEEN.take(), [], "the done read is no scheduling point");
    let _ = set_scheduler(None);
}

#[test]
fn a_panicking_init_makes_no_point_as_it_unwinds() {
    let _g = shared();
    static SEEN: Recorder = Recorder::new();
    let cell = fresh::<u32>();
    SEEN.watch(&cell.slot);
    let _ = panic_of(|| {
        let _ = cached(Cells::PROCESS, cell, || panic!("no SPX quote"));
    });
    assert_eq!(SEEN.take(), [(EMPTY, true)], "the claim's point only: the guard's drop makes none while panicking");
    assert_eq!(cell.slot.state.load(SeqCst), EMPTY);
    let _ = set_scheduler(None);
}

#[test]
fn an_install_makes_its_point_before_it_publishes() {
    let _g = shared();
    static SEEN: Recorder = Recorder::new();
    let cell = fresh::<u32>();
    SEEN.watch(&cell.slot);
    assert_eq!(Cells::PROCESS.put(&NoOs, cell, 4), &4);
    assert_eq!(SEEN.take(), [(EMPTY, true)]);
    assert_eq!(Cells::PROCESS.put(&NoOs, cell, 5), &4);
    assert_eq!(SEEN.take(), [(DONE, false)], "every install is a point, a late one too");
    let _ = set_scheduler(None);
}

#[test]
fn a_look_that_answers_none_makes_one_point_and_claims_nothing() {
    let _g = shared();
    static SEEN: Recorder = Recorder::new();
    let mark = running(ProcessGeneration.current());
    let cell = fresh::<u32>();
    let (started, init_started) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let a = thread::spawn(move || {
        cached(Cells::PROCESS, cell, || {
            started.send(()).expect("the test waits");
            released.recv().expect("the test releases");
            1
        })
        .copied()
    });
    init_started.recv().expect("init started");
    SEEN.watch(&cell.slot);
    assert_eq!(cached(Cells::PROCESS, cell, || 2), None);
    assert_eq!(SEEN.take(), [(mark, true)]);
    let _ = set_scheduler(None);
    release.send(()).expect("a waits");
    assert_eq!(a.join().expect("a"), Some(1));
}

/// A scheduler that unwinds at chosen points of its thread, as a simulator does to end a run.
struct Stopping {
    calls: AtomicUsize,
    at: &'static [usize],
}

impl Stopping {
    const fn new(at: &'static [usize]) -> Self {
        Self { calls: AtomicUsize::new(0), at }
    }

    /// Installs this scheduler on the calling thread, counting its points from zero.
    fn install(&'static self) {
        self.calls.store(0, SeqCst);
        let _ = set_scheduler(Some(self));
    }
}

impl Scheduler for Stopping {
    fn point(&self) {
        let n = self.calls.fetch_add(1, SeqCst) + 1;
        assert!(!self.at.contains(&n), "simulator: run stopped at point {n}");
    }
    fn block(&self, _: Timestamp, ready: &dyn Fn() -> bool) {
        while !ready() {
            thread::yield_now();
        }
    }
    fn advanced(&self, _: Timestamp) {}
}

/// Returns how many claims this thread's list holds.
fn claims_held() -> usize {
    CLAIMS.with(|claims| {
        let mut n = 0;
        claims.each(|_| n += 1);
        n
    })
}

#[test]
fn a_point_that_unwinds_at_the_claim_leaves_no_claim_behind() {
    let _g = shared();
    static STOP: Stopping = Stopping::new(&[1]);
    let cell = fresh::<u32>();
    for _ in 0..=MAX_NESTED_INITS {
        STOP.install();
        let message = panic_of(|| {
            let _ = cached(Cells::PROCESS, cell, || 1);
        });
        let _ = set_scheduler(None);
        assert!(message.contains("run stopped at point 1"), "{message}");
        assert_eq!((claims_held(), cell.slot.state.load(SeqCst)), (0, EMPTY), "no entry and no mark");
    }
    let (started, init_started) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let a = thread::spawn(move || {
        cached(Cells::PROCESS, cell, || {
            started.send(()).expect("the test waits");
            released.recv().expect("the test releases");
            2
        })
        .copied()
    });
    init_started.recv().expect("init started");
    let mine = catch_unwind(AssertUnwindSafe(|| cached(Cells::PROCESS, cell, || 3).copied()));
    release.send(()).expect("a waits");
    assert_eq!(a.join().expect("a"), Some(2));
    assert!(matches!(mine, Ok(None)), "a plain look while another thread runs init answers `None`, never re-entry");
}

#[test]
fn a_point_that_unwinds_beside_a_panicking_init_neither_aborts_nor_leaves_a_mark() {
    let _g = shared();
    static STOP: Stopping = Stopping::new(&[2, 3]);
    let cell = fresh::<u32>();
    STOP.install();
    let message = panic_of(|| {
        let _ = cached(Cells::PROCESS, cell, || panic!("init: no SPX quote"));
    });
    let _ = set_scheduler(None);
    assert_eq!(message, "init: no SPX quote", "the init's own panic, and no second one in the guard");
    assert_eq!((claims_held(), cell.slot.state.load(SeqCst)), (0, EMPTY));
    assert_eq!(cached(Cells::PROCESS, cell, || 4), Some(&4), "the next look runs init again");
}

#[test]
fn a_point_that_unwinds_after_an_init_ends_leaves_the_cell_done() {
    let _g = shared();
    static STOP: Stopping = Stopping::new(&[2]);
    let cell = fresh::<u32>();
    STOP.install();
    let message = panic_of(|| {
        let _ = cached(Cells::PROCESS, cell, || 5);
    });
    let _ = set_scheduler(None);
    assert!(message.contains("run stopped at point 2"), "{message}");
    assert_eq!((claims_held(), cell.slot.state.load(SeqCst)), (0, DONE));
    assert_eq!(cached(Cells::PROCESS, cell, || 6), Some(&5));
}
