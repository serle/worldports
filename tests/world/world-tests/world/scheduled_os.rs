//! `ScheduledOs`: the waits of a world whose threads take turns, over a scheduler that runs one
//! thread at a time.
//!
//! Doors: `os.futex_wait_by`, `os.futex_wake`, `os.spin_wait_by`, `os.spin_wait64_by`,
//! `os.spin_until_by`, `Scheduler`, `cached_by`.

use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, AtomicU64, Ordering::SeqCst},
    },
    thread,
    time::Duration,
};

use world_tests::SimThreads;
use worldports::{Clock, NoEnv, NoFs, NoLoader, NoNet, NoProcesses, NoRandom, NoShm, NoSignals, Os, ScheduledOs, Scheduler, Timestamp, WaitEnd, Watched, World, WorldCell, scheduler, set_scheduler};
use worldports_host::{ManualClock, parts};

/// One thread runs at a time, the one whose number `turn` is; the turn goes round the living
/// threads at every point, and a blocked one passes it on until it is ready.
struct Turns {
    state: Mutex<(usize, Vec<bool>)>,
    moved: Condvar,
}

thread_local! {
    static ME: Cell<usize> = const { Cell::new(0) };
}

impl Turns {
    fn new(threads: usize) -> &'static Self {
        Box::leak(Box::new(Self {
            state: Mutex::new((0, vec![true; threads])),
            moved: Condvar::new(),
        }))
    }
    fn lock(&self) -> MutexGuard<'_, (usize, Vec<bool>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn mine(&self) {
        let me = ME.get();
        drop(self.moved.wait_while(self.lock(), |s| s.0 != me).unwrap_or_else(PoisonError::into_inner));
    }
    fn pass(&self) {
        let mut s = self.lock();
        let n = s.1.len();
        if let Some(next) = (1..=n).map(|k| (s.0 + k) % n).find(|&t| s.1[t]) {
            s.0 = next;
        }
        drop(s);
        self.moved.notify_all();
    }
}

impl Scheduler for Turns {
    fn point(&self) {
        self.pass();
        self.mine();
    }
    fn block(&self, _until: Timestamp, ready: &dyn Fn() -> bool) {
        while !ready() {
            self.point();
        }
    }
    fn advanced(&self, _to: Timestamp) {
        self.point();
    }
}

/// Runs `programs` on a thread each, one at a time, in turn from the first.
fn run(programs: Vec<Box<dyn FnOnce() + Send + '_>>) {
    let turns = Turns::new(programs.len());
    thread::scope(|s| {
        for (me, program) in programs.into_iter().enumerate() {
            s.spawn(move || {
                ME.set(me);
                set_scheduler(Some(turns));
                turns.mine();
                let ran = catch_unwind(AssertUnwindSafe(program));
                set_scheduler(None);
                turns.lock().1[me] = false;
                turns.pass();
                ran.unwrap_or_else(|p| resume_unwind(p));
            });
        }
    });
}

fn part() -> (ManualClock, ScheduledOs<ManualClock>) {
    let clock = ManualClock::at("2026-12-18T14:30:00Z");
    (clock.clone(), ScheduledOs::new(clock))
}

/// Moves the clock and lets every other thread run: a hand-moved clock makes no point of its own.
fn step(clock: &ManualClock, by: Duration) {
    clock.advance(by);
    if let Some(hook) = scheduler() {
        hook.point();
    }
}

const HOUR: Duration = Duration::from_secs(3600);

#[test]
fn a_futex_wait_ends_by_a_wake_and_not_by_the_store() {
    let (clock, os) = part();
    let (word, order) = (AtomicU32::new(0), Mutex::new(Vec::new()));
    let far = clock.now() + HOUR;
    let say = |s: &'static str| order.lock().unwrap().push(s);
    run(vec![
        Box::new(|| {
            assert_eq!(os.futex_wait_by(&word, 0, far), Some(WaitEnd::Woken));
            say("woken");
        }),
        Box::new(|| {
            word.store(1, SeqCst);
            step(&clock, Duration::from_secs(1));
            step(&clock, Duration::from_secs(1));
            say("stored");
            assert_eq!(os.futex_wait_by(&word, 0, far), Some(WaitEnd::Changed));
            assert_eq!(os.futex_wake(&word, 8), 1);
            assert_eq!(os.futex_wake(&word, 8), 0, "a waiter is woken once");
        }),
    ]);
    assert_eq!(*order.lock().unwrap(), ["stored", "woken"]);
}

#[test]
fn a_wake_reaches_as_many_waiters_as_it_names_and_only_those_of_its_word() {
    let (clock, os) = part();
    let (word, other, woken) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let (soon, far) = (clock.now() + Duration::from_secs(1), clock.now() + HOUR);
    let waits = || {
        if os.futex_wait_by(&word, 0, far) == Some(WaitEnd::Woken) {
            woken.fetch_add(1, SeqCst);
        }
    };
    run(vec![
        Box::new(waits),
        Box::new(waits),
        Box::new(|| assert_eq!(os.futex_wait_by(&other, 0, soon), None, "its word is never woken")),
        Box::new(|| {
            assert_eq!(os.futex_wake(&word, 1), 1);
            step(&clock, Duration::from_secs(2));
            assert_eq!(woken.load(SeqCst), 1);
            assert_eq!(os.futex_wake(&word, u32::MAX), 1);
        }),
    ]);
    assert_eq!(woken.load(SeqCst), 2);
}

#[test]
fn a_spin_ends_by_the_store_or_at_its_deadline() {
    let (clock, os) = part();
    let (narrow, wide, asked) = (AtomicU32::new(0), AtomicU64::new(0), AtomicU32::new(0));
    let (soon, far) = (clock.now() + Duration::from_secs(1), clock.now() + HOUR);
    run(vec![
        Box::new(|| {
            assert_eq!(os.spin_wait_by(&narrow, 0, far), Some(7));
            assert_eq!(os.spin_wait64_by(&wide, 0, far), Some(1 << 40));
            let done = || {
                asked.fetch_add(1, SeqCst);
                (narrow.load(SeqCst) == 9).then_some("nine")
            };
            assert_eq!(os.spin_until_by(&[Watched::from(&narrow)], far, done), Some("nine"));
            assert!(asked.load(SeqCst) <= 3, "asked only when the word has moved");
        }),
        Box::new(|| {
            let never = AtomicU32::new(0);
            assert_eq!(os.spin_wait_by(&never, 0, soon), None);
            assert_eq!(os.spin_until_by(&[], soon, || None::<()>), None);
        }),
        Box::new(|| {
            narrow.store(7, SeqCst);
            step(&clock, Duration::from_secs(2));
            wide.store(1 << 40, SeqCst);
            step(&clock, Duration::from_secs(2));
            narrow.store(8, SeqCst);
            step(&clock, Duration::from_secs(2));
            narrow.store(9, SeqCst);
        }),
    ]);
}

#[test]
fn a_wait_with_no_scheduler_panics_unless_it_need_not_block() {
    let (clock, os) = part();
    let (word, far) = (AtomicU32::new(3), clock.now() + HOUR);
    assert_eq!(os.futex_wait_by(&word, 0, far), Some(WaitEnd::Changed));
    assert_eq!(os.spin_wait_by(&word, 0, far), Some(3));
    let blocked = catch_unwind(AssertUnwindSafe(|| os.futex_wait_by(&word, 3, far)));
    assert!(blocked.is_err());
    assert_eq!(os.futex_wake(&word, 8), 0, "the wait that unwound left no waiter behind");
}

#[test]
fn a_cells_second_reader_waits_for_the_first_ones_init() {
    static CLOSE: WorldCell<u32> = WorldCell::new();
    let (clock, os) = part();
    let far = clock.now() + HOUR;
    let w = parts! {
        clock: clock.clone(),
        fs: NoFs,
        env: NoEnv,
        os: os,
        net: NoNet,
        processes: NoProcesses,
        signals: NoSignals,
        shm: NoShm,
        loader: NoLoader,
        random: NoRandom,
        threads: SimThreads,
    };
    let (runs, read) = (AtomicU32::new(0), AtomicU32::new(0));
    let reads = || {
        let init = || {
            runs.fetch_add(1, SeqCst);
            w.clock().sleep_by(w.clock().now() + Duration::from_secs(1));
            6050
        };
        assert_eq!(w.cached_by(&CLOSE, far, init), Some(&6050));
        read.fetch_add(1, SeqCst);
    };
    run(vec![
        Box::new(reads),
        Box::new(reads),
        Box::new(|| {
            while read.load(SeqCst) < 2 {
                step(&clock, Duration::from_secs(1));
            }
        }),
    ]);
    assert_eq!(runs.load(SeqCst), 1);
}
