//! loom models of the lock algorithms over an emulated futex, with a deadline that a thread of
//! the model fires: `timed_mutex` (the swap-first lock, a wake that raced a deadline, and the
//! condition variable's forward) and
//! `barrier_word` (arrival and leave by compare-exchange). Run with
//! `RUSTFLAGS="--cfg worldports_loom" cargo test -p worldports-host --lib loom_models` (not
//! `--cfg loom`, which a dependency answers by compiling its own items out).

use core::sync::atomic::Ordering;

use loom::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize},
    },
    thread,
};

use super::word::{self, Futex, Word32};

/// A futex word: the word, and the queue its waiters sleep in.
#[derive(Default)]
pub(crate) struct Word {
    pub(crate) v: AtomicU32,
    sleep: Mutex<Queue>,
    woken: Condvar,
}

/// A futex's queue: the sleepers, and the wakes granted to them and not yet taken. A wake goes to
/// one sleeper and is never lost to a sleeper's deadline; a sleeper with no deadline wakes only by
/// a granted wake, never spuriously, so a lost wake leaves it asleep and loom reports a deadlock.
#[derive(Default)]
struct Queue {
    sleepers: u32,
    granted: u32,
}

impl Word32 for Word {
    fn load(&self, order: Ordering) -> u32 {
        self.v.load(order)
    }
    fn swap(&self, v: u32, order: Ordering) -> u32 {
        self.v.swap(v, order)
    }
    fn compare_exchange(&self, current: u32, new: u32, success: Ordering, failure: Ordering) -> Result<u32, u32> {
        self.v.compare_exchange(current, new, success, failure)
    }
    fn fetch_add(&self, v: u32, order: Ordering) -> u32 {
        self.v.fetch_add(v, order)
    }
}

/// A deadline a thread of the model fires.
#[derive(Default)]
pub(crate) struct Deadline {
    passed: AtomicBool,
}

/// The emulated futex of one waiter: `deadline` is `None` for a waiter with no deadline.
pub(crate) struct Emulated<'a> {
    pub(crate) deadline: Option<&'a Deadline>,
}

impl Futex for Emulated<'_> {
    type Word = Word;

    fn wait(&self, word: &Word, expected: u32) -> bool {
        let mut q = word.sleep.lock().expect("no model thread panics");
        if word.v.load(Ordering::SeqCst) != expected || self.passed() {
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
            q = word.woken.wait(q).expect("no model thread panics");
        }
    }

    fn wake(&self, word: &Word, n: u32) {
        let mut q = word.sleep.lock().expect("no model thread panics");
        q.granted += n.min(q.sleepers - q.granted);
        word.woken.notify_all();
    }

    fn passed(&self) -> bool {
        self.deadline.is_some_and(|d| d.passed.load(Ordering::SeqCst))
    }
}

/// Fires `deadline`, waking every sleeper on `words`.
pub(crate) fn fire(deadline: &Deadline, words: &[&Word]) {
    deadline.passed.store(true, Ordering::SeqCst);
    for w in words {
        let _held = w.sleep.lock().expect("no model thread panics");
        w.woken.notify_all();
    }
}

/// The mutex: one holder at a time, and a waiter with no deadline is never left asleep on a free
/// lock while another waiter's deadline passes (loom reports the stranded waiter as a deadlock).
#[test]
fn timed_mutex_one_holder_and_none_stranded() {
    loom::model(|| {
        let state = Arc::new((Word::default(), AtomicUsize::new(0), Deadline::default()));
        let mut threads = Vec::new();
        for has_deadline in [true, false] {
            let s = Arc::clone(&state);
            threads.push(thread::spawn(move || {
                let f = Emulated {
                    deadline: has_deadline.then_some(&s.2),
                };
                if word::try_lock(&s.0) || word::lock_contended(&f, &s.0) {
                    assert_eq!(s.1.fetch_add(1, Ordering::SeqCst), 0, "one holder");
                    s.1.fetch_sub(1, Ordering::SeqCst);
                    word::unlock(&f, &s.0);
                }
            }));
        }
        let s = Arc::clone(&state);
        threads.push(thread::spawn(move || fire(&s.2, &[&s.0])));
        for t in threads {
            t.join().expect("no model thread panics");
        }
        assert_eq!(state.0.v.load(Ordering::SeqCst), word::FREE, "the lock is free at the end");
    });
}

/// The mutex's wake: with the lock held, a waiter with a deadline and one without both asleep, the
/// unlock's one wake may reach the timed waiter as its deadline passes. It must take the lock and
/// pass the wake on by its own unlock; a waiter that read its deadline first would leave with the
/// only wake, and the other would sleep on a free lock (loom reports the deadlock).
#[test]
fn timed_mutex_passes_on_a_wake_its_deadline_raced() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(3);
    model.check(|| {
        let state = Arc::new((Word::default(), AtomicUsize::new(0), Deadline::default()));
        assert!(word::try_lock(&state.0), "the test's thread holds the lock first");
        let mut threads = Vec::new();
        for has_deadline in [true, false] {
            let s = Arc::clone(&state);
            threads.push(thread::spawn(move || {
                let f = Emulated {
                    deadline: has_deadline.then_some(&s.2),
                };
                if word::try_lock(&s.0) || word::lock_contended(&f, &s.0) {
                    s.1.fetch_add(1, Ordering::SeqCst);
                    word::unlock(&f, &s.0);
                } else {
                    assert!(has_deadline, "only a waiter with a deadline gives up");
                }
            }));
        }
        let s = Arc::clone(&state);
        threads.push(thread::spawn(move || fire(&s.2, &[&s.0])));
        word::unlock(&Emulated { deadline: None }, &state.0);
        for t in threads {
            t.join().expect("no model thread panics");
        }
        assert!(state.1.load(Ordering::SeqCst) >= 1, "the waiter with no deadline took the lock");
        assert_eq!(state.0.v.load(Ordering::SeqCst), word::FREE, "the lock is free at the end");
    });
}

/// The condition variable: one item is published with one notify, to a waiter with a deadline
/// and one without. If the timed waiter takes the item, the test's thread publishes a second for
/// the other; if its deadline passes after the notify, it passes the notify on. Either way the
/// waiter with no deadline ends (loom reports one left asleep as a deadlock) and every item is
/// taken.
#[test]
fn timed_mutex_condvar_forwards_a_notify() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(3);
    model.check(|| {
        let state = Arc::new((Word::default(), Word::default(), AtomicUsize::new(0), Deadline::default()));
        let publish = |s: &(Word, Word, AtomicUsize, Deadline)| {
            let f = Emulated { deadline: None };
            assert!(word::try_lock(&s.0) || word::lock_contended(&f, &s.0));
            s.2.fetch_add(1, Ordering::SeqCst);
            word::notify(&f, &s.1, 1);
            word::unlock(&f, &s.0);
        };
        let take = |s: &(Word, Word, AtomicUsize, Deadline), has_deadline: bool| -> bool {
            let f = Emulated {
                deadline: has_deadline.then_some(&s.3),
            };
            if !(word::try_lock(&s.0) || word::lock_contended(&f, &s.0)) {
                return false;
            }
            while s.2.load(Ordering::SeqCst) == 0 {
                if !word::condvar_wait(&f, &s.1, &s.0) {
                    return false;
                }
            }
            s.2.fetch_sub(1, Ordering::SeqCst);
            word::unlock(&f, &s.0);
            true
        };
        let s = Arc::clone(&state);
        let timed = thread::spawn(move || take(&s, true));
        let s = Arc::clone(&state);
        let untimed = thread::spawn(move || assert!(take(&s, false), "a waiter with no deadline takes an item"));
        let s = Arc::clone(&state);
        let publisher = thread::spawn(move || publish(&s));
        let s = Arc::clone(&state);
        let firing = thread::spawn(move || fire(&s.3, &[&s.0, &s.1]));
        publisher.join().expect("no model thread panics");
        firing.join().expect("no model thread panics");
        if timed.join().expect("no model thread panics") {
            publish(&state);
        }
        untimed.join().expect("no model thread panics");
        assert_eq!(state.2.load(Ordering::SeqCst), 0, "every item is taken");
    });
}

/// The barrier word: a barrier of three, one thread with a deadline. If it leaves, the test's
/// own thread arrives in its place; either way exactly one generation completes with three
/// counted, one leader and two followers, and a thread with no deadline is always released
/// (loom reports one left waiting as a deadlock).
#[test]
fn barrier_word_completes_whole_generations() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    model.check(|| {
        let state = Arc::new((Word::default(), AtomicUsize::new(0), AtomicUsize::new(0), Deadline::default()));
        let arrive = |s: &(Word, AtomicUsize, AtomicUsize, Deadline), has_deadline: bool| -> bool {
            let f = Emulated {
                deadline: has_deadline.then_some(&s.3),
            };
            match word::barrier_wait(&f, &s.0, 3) {
                Some(true) => drop(s.1.fetch_add(1, Ordering::SeqCst)),
                Some(false) => drop(s.2.fetch_add(1, Ordering::SeqCst)),
                None => return false,
            }
            true
        };
        let s = Arc::clone(&state);
        let timed = thread::spawn(move || arrive(&s, true));
        let untimed: Vec<_> = (0..2)
            .map(|_| {
                let s = Arc::clone(&state);
                thread::spawn(move || assert!(arrive(&s, false), "a thread with no deadline is released"))
            })
            .collect();
        let s = Arc::clone(&state);
        let firing = thread::spawn(move || fire(&s.3, &[&s.0]));
        if !timed.join().expect("no model thread panics") {
            assert!(arrive(&state, false), "the replacement completes the generation");
        }
        firing.join().expect("no model thread panics");
        for t in untimed {
            t.join().expect("no model thread panics");
        }
        assert_eq!((state.1.load(Ordering::SeqCst), state.2.load(Ordering::SeqCst)), (1, 2));
    });
}
