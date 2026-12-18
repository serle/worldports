//! Unit tests of the scheduler hook's view of the cells: the order of a look's points, the
//! `init_began` and `init_ended` calls and its futex calls, recorded on the thread by a recording
//! scheduler and a recording `Os`; and the ids the hook names cells by.

use core::{
    any,
    cell::RefCell,
    hash::{Hash, Hasher},
    num::NonZeroUsize,
    ptr,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst},
};
use std::{
    hash::DefaultHasher,
    panic::{AssertUnwindSafe, catch_unwind},
    thread_local,
    vec::Vec,
};

use super::{
    Cells, WorldCell,
    fork::{CLAIMS, ProcessGeneration},
    slot::{Atoms, EMPTY, Generation, running},
    tests::{fresh, shared},
};
use crate::{
    Arch, CellId, CpuFeatures, Descriptors, ForkGuard, LibraryFd, Never, NoOs, Os, Pgid, Pid, Pthread, Scheduler, Tid, Timestamp, WaitEnd, WallClockId, WallTime, Watched, scheduler, set_scheduler,
};

/// What this thread's scheduler and `Os` were told, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Point,
    Began(CellId),
    Ended(CellId),
    Wait(usize),
    Wake(usize),
}

thread_local! {
    /// This thread's record.
    static LOG: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

fn record(seen: Seen) {
    LOG.with_borrow_mut(|log| log.push(seen));
}

/// Returns this thread's record, emptying it.
fn take() -> Vec<Seen> {
    LOG.with_borrow_mut(core::mem::take)
}

/// A scheduler that records each call; its `init_began` panics when `fails`.
struct Recording {
    fails: bool,
}

impl Scheduler for Recording {
    fn point(&self) {
        record(Seen::Point);
    }
    fn block(&self, _: Timestamp, _ready: &dyn Fn() -> bool) {}
    fn advanced(&self, _: Timestamp) {}
    fn init_began(&self, cell: CellId) {
        record(Seen::Began(cell));
        assert!(!self.fails, "the scheduler's graph is borrowed already");
    }
    fn init_ended(&self, cell: CellId) {
        record(Seen::Ended(cell));
    }
}

static RECORDING: Recording = Recording { fails: false };
static FAILING: Recording = Recording { fails: true };

/// Runs `f` with `s` as this thread's scheduler and an empty record, and returns `f`'s answer
/// with the record.
fn under<T>(s: &'static Recording, f: impl FnOnce() -> T) -> (T, Vec<Seen>) {
    let _ = take();
    let previous = set_scheduler(Some(s));
    let answer = f();
    let _ = set_scheduler(previous);
    (answer, take())
}

/// `NoOs`, with each futex call recorded.
#[derive(Clone, Copy, Debug)]
struct RecordingOs;

impl Descriptors for RecordingOs {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

impl ForkGuard for RecordingOs {
    fn is_forked(&self) -> bool {
        false
    }
}

impl Os for RecordingOs {
    type Mapping = Never;
    type Fd = Never;
    type Pidfd = Never;
    type Poller = Never;
    type Ring<I: crate::RingIssuer> = Never;
    type Completion<'r, I: crate::RingIssuer> = Never;
    type ForkGuard = Self;

    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        NoOs.clock_gettime(clock)
    }
    fn getpid(&self) -> Pid {
        NoOs.getpid()
    }
    fn getppid(&self) -> Pid {
        NoOs.getppid()
    }
    fn gettid(&self) -> Tid {
        NoOs.gettid()
    }
    fn getpgrp(&self) -> Pgid {
        NoOs.getpgrp()
    }
    fn pthread_self(&self) -> Pthread {
        NoOs.pthread_self()
    }
    fn geteuid(&self) -> u32 {
        NoOs.geteuid()
    }
    fn getuid(&self) -> u32 {
        NoOs.getuid()
    }
    fn page_size(&self) -> NonZeroUsize {
        NoOs.page_size()
    }
    fn cpu_features(&self) -> CpuFeatures {
        CpuFeatures::empty(Arch::X86_64)
    }
    fn futex_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd> {
        record(Seen::Wait(ptr::from_ref(word).addr()));
        NoOs.futex_wait_by(word, expected, deadline)
    }
    fn futex_wake(&self, word: &AtomicU32, n: u32) -> u32 {
        record(Seen::Wake(ptr::from_ref(word).addr()));
        NoOs.futex_wake(word, n)
    }
    fn spin_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<u32> {
        NoOs.spin_wait_by(word, expected, deadline)
    }
    fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, deadline: Timestamp) -> Option<u64> {
        NoOs.spin_wait64_by(word, expected, deadline)
    }
    fn spin_until_by<T>(&self, watch: &[Watched<'_>], deadline: Timestamp, done: impl FnMut() -> Option<T>) -> Option<T> {
        NoOs.spin_until_by(watch, deadline, done)
    }
    fn fork_guard(&self) -> Self {
        Self
    }
}

/// A look at `cell` in the process's cells through the recording `Os`, with `deadline`.
fn look<T: Send + Sync + 'static>(cell: &'static WorldCell<T>, deadline: Option<Timestamp>, init: impl FnOnce() -> T) -> Option<&'static T> {
    Cells::PROCESS.look(|| &RecordingOs, cell, deadline, init)
}

/// The address of `cell`'s state word.
fn word_of<T>(cell: &'static WorldCell<T>) -> usize {
    ptr::from_ref(&cell.slot.state).addr()
}

/// Returns the id the hook was told of first in `seen`.
fn began(seen: &[Seen]) -> CellId {
    seen.iter()
        .find_map(|s| match s {
            Seen::Began(id) => Some(*id),
            _ => None,
        })
        .expect("the hook was told an init began")
}

#[test]
fn a_look_at_an_empty_cell_tells_the_hook_around_init_between_its_points_and_wakes_no_one() {
    let _g = shared();
    let cell = fresh::<u32>();
    let (got, seen) = under(&RECORDING, || {
        look(cell, None, || {
            if let Some(s) = scheduler() {
                s.point(); // the init's own
            }
            1
        })
    });
    assert_eq!(got, Some(&1));
    let id = began(&seen);
    let w = word_of(cell);
    assert_eq!(seen, [Seen::Point, Seen::Began(id), Seen::Point, Seen::Ended(id), Seen::Point], "no thread waited: no wake");
    assert_eq!(id.word_addr(), w);
    assert_eq!(id.value_type(), any::type_name::<u32>());
    let (again, seen) = under(&RECORDING, || look(cell, None, || 2));
    assert_eq!((again, seen), (Some(&1), Vec::new()), "a look that finds the value tells nothing");
}

/// With a thread counted as waiting on the cell, each move of the word off a running mark is
/// followed by a wake, after the hook is told `init` ended: the end of `init`, a panicking
/// `init`, and an install.
#[test]
fn a_counted_waiter_is_woken_after_the_hook_is_told_init_ended() {
    let _g = shared();
    let (cell, panicking, installed) = (fresh::<u32>(), fresh::<u32>(), fresh::<u32>());
    for counted in [cell, panicking, installed] {
        counted.slot.add_waiter(); // a thread about to sleep on the word
    }
    let (got, seen) = under(&RECORDING, || look(cell, None, || 1));
    let id = began(&seen);
    assert_eq!(got, Some(&1));
    assert_eq!(seen, [Seen::Point, Seen::Began(id), Seen::Ended(id), Seen::Wake(word_of(cell)), Seen::Point]);

    let (caught, seen) = under(&RECORDING, || catch_unwind(AssertUnwindSafe(|| look(panicking, None, || panic!("no SPX quote")))));
    let id = began(&seen);
    assert!(caught.is_err());
    assert_eq!(seen, [Seen::Point, Seen::Began(id), Seen::Ended(id), Seen::Wake(word_of(panicking))], "no point while it unwinds");

    let (stored, seen) = under(&RECORDING, || *Cells::PROCESS.put(&RecordingOs, installed, 5));
    assert_eq!((stored, seen), (5, vec![Seen::Point, Seen::Wake(word_of(installed))]));
    for counted in [cell, panicking, installed] {
        counted.slot.remove_waiter();
    }
}

#[test]
fn the_id_is_the_word_the_waiters_futex_is_handed() {
    let _g = shared();
    let cell = fresh::<u64>();
    cell.slot.state.store(running(ProcessGeneration.current()), SeqCst); // another thread's claim
    let (got, waited) = under(&RECORDING, || look(cell, Some(Timestamp::ZERO), || 3));
    assert_eq!(got, None);
    assert_eq!(waited, [Seen::Wait(word_of(cell)), Seen::Point]);
    assert!(!cell.slot.has_waiters(), "a wait that ended is off the count");
    let (got, looked) = under(&RECORDING, || look(cell, None, || 3));
    assert_eq!((got, looked), (None, vec![Seen::Point]), "a look that never waits is never counted and never sleeps");
    cell.slot.state.store(EMPTY, SeqCst);
    let (_, seen) = under(&RECORDING, || look(cell, None, || 4));
    assert_eq!(began(&seen).word_addr(), word_of(cell));
}

#[test]
fn an_init_that_panics_tells_the_hook_it_ended_and_wakes_no_one() {
    let _g = shared();
    let cell = fresh::<u32>();
    let (caught, seen) = under(&RECORDING, || catch_unwind(AssertUnwindSafe(|| look(cell, None, || panic!("no SPX quote")))));
    assert!(caught.is_err());
    let id = began(&seen);
    assert_eq!(seen, [Seen::Point, Seen::Began(id), Seen::Ended(id)], "no point while it unwinds, and no wake with no waiter");
    assert_eq!(cell.slot.state.load(SeqCst), EMPTY);
}

#[test]
fn an_install_tells_the_hook_nothing() {
    let _g = shared();
    let cell = fresh::<u32>();
    let (stored, seen) = under(&RECORDING, || *Cells::PROCESS.put(&RecordingOs, cell, 5));
    assert_eq!(stored, 5);
    assert_eq!(seen, [Seen::Point], "its point, and no wake with no waiter");
}

#[test]
fn a_hook_that_unwinds_as_init_begins_leaves_the_cell_empty_and_names_it_ended() {
    let _g = shared();
    let cell = fresh::<u32>();
    let (caught, seen) = under(&FAILING, || catch_unwind(AssertUnwindSafe(|| look(cell, None, || 6))));
    assert!(caught.is_err(), "the hook's panic reaches the caller");
    let id = began(&seen);
    assert_eq!(seen, [Seen::Point, Seen::Began(id), Seen::Ended(id)]);
    let claims = CLAIMS.with(|claims| {
        let mut n = 0;
        claims.each(|_| n += 1);
        n
    });
    assert_eq!((claims, cell.slot.state.load(SeqCst)), (0, EMPTY), "no claim and no mark left behind");
    assert_eq!(look(cell, None, || 7), Some(&7), "the next look runs init");
}

#[test]
fn an_id_compares_and_hashes_by_its_word_alone() {
    let _g = shared();
    let hash = |id: CellId| {
        let mut h = DefaultHasher::new();
        id.hash(&mut h);
        h.finish()
    };
    let (a, b) = (CellId::new(0x1000, "u32"), CellId::new(0x1000, "alloc::string::String"));
    assert_eq!((a, hash(a)), (b, hash(b)));
    assert_ne!(a, CellId::new(0x2000, "u32"));
    let (one, two) = (fresh::<u32>(), fresh::<u32>());
    let ids: Vec<CellId> = [one, two].into_iter().map(|c| began(&under(&RECORDING, || look(c, None, || 8)).1)).collect();
    assert_ne!(ids[0], ids[1], "two cells of one type are two ids");
    assert_eq!(ids[0].value_type(), ids[1].value_type());
}
