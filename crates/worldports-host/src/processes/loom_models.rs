//! loom models of a child's reap word over the threads' emulated futex: one waiter at a time asks
//! the kernel, the child is reaped once, and every waiter with no deadline learns its status. Run
//! with `RUSTFLAGS="--cfg worldports_loom" cargo test -p worldports-host --lib loom_models`.

use core::sync::atomic::Ordering;

use loom::{
    sync::{Arc, atomic::AtomicUsize},
    thread,
};
use worldports::ExitStatus;

use super::reap::{self, Claim};
use crate::threads::{
    loom_models::{Deadline, Emulated, Word, fire},
    word::{Futex, Word32},
};

/// The model's child and its kernel: `ended` turns 1 when it exits, with a wake, as its pidfd
/// turns readable; and the count of `waitid`s that reaped it.
#[derive(Default)]
struct Child {
    state: Word,
    status: Word,
    ended: Word,
    reaped: AtomicUsize,
}

impl Child {
    /// `waitid` with `WNOHANG`: the status once it ended, a second reap being the kernel's
    /// `ECHILD`, which the word must never let happen.
    fn ask(&self) -> Option<ExitStatus> {
        if self.ended.load(Ordering::SeqCst) == 0 {
            return None;
        }
        assert_eq!(self.reaped.fetch_add(1, Ordering::SeqCst), 0, "reaped once");
        Some(ExitStatus::Exited(7))
    }

    /// The child exits: its pidfd turns readable, waking every waiter on it.
    fn exit(&self) {
        self.ended.swap(1, Ordering::SeqCst);
        Emulated { deadline: None }.wake(&self.ended, u32::MAX);
    }

    /// `Processes::wait_by` over the word, as `waited` runs it: the deadline is read before each
    /// claim, and a sleep or a wait that reaches it is followed by one more claim. `None` only
    /// when a claim made once `f`'s deadline had passed found the child not reaped.
    fn wait_by(&self, f: &Emulated<'_>) -> Option<ExitStatus> {
        let mut last = false;
        loop {
            let passed = last || f.passed();
            match reap::claim(&self.state, &self.status) {
                Claim::Reaped(s) => return Some(s),
                Claim::Busy => {
                    if passed {
                        return None;
                    }
                    last = !reap::sleep_while_reaping(f, &self.state);
                    continue;
                }
                Claim::Won => {
                    let found = self.ask();
                    reap::settle(f, &self.state, &self.status, found);
                    if found.is_some() {
                        return found;
                    }
                }
            }
            if passed {
                return None;
            }
            // The wait for the pidfd to turn readable.
            last = !f.wait(&self.ended, 0);
        }
    }
}

/// Two waiters, one with a deadline that a third thread fires, and the child's exit: the child is
/// reaped once, the waiter with no deadline learns the status (loom reports one left asleep as a
/// deadlock), and any waiter answering a status answers the child's.
#[test]
fn reap_word_reaps_once_and_strands_no_waiter() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    model.check(|| {
        let state = Arc::new((Child::default(), Deadline::default()));
        let mut waiters = Vec::new();
        for has_deadline in [true, false] {
            let s = Arc::clone(&state);
            waiters.push(thread::spawn(move || {
                let f = Emulated {
                    deadline: has_deadline.then_some(&s.1),
                };
                (has_deadline, s.0.wait_by(&f))
            }));
        }
        let s = Arc::clone(&state);
        let fires = thread::spawn(move || {
            let reaped_first = s.0.state.load(Ordering::SeqCst) == reap::REAPED;
            fire(&s.1, &[&s.0.state, &s.0.ended]);
            reaped_first
        });
        state.0.exit();
        let reaped_first = fires.join().expect("no model thread panics");
        for w in waiters {
            let (has_deadline, answer) = w.join().expect("no model thread panics");
            match answer {
                Some(s) => assert_eq!(s, ExitStatus::Exited(7)),
                None => {
                    assert!(has_deadline, "only a waiter with a deadline gives up");
                    assert!(!reaped_first, "a child reaped before the deadline is never answered `None`");
                }
            }
        }
        assert_eq!(state.0.reaped.load(Ordering::SeqCst), 1, "the child was reaped");
    });
}

/// A reaper's "not yet" gives the word back: a waiter asleep behind it wakes and takes the word
/// itself, and the later reap is the only one.
#[test]
fn reap_word_not_yet_hands_the_word_on() {
    loom::model(|| {
        let state = Arc::new(Child::default());
        let s = Arc::clone(&state);
        let early = thread::spawn(move || {
            if reap::claim(&s.state, &s.status) == Claim::Won {
                let found = s.ask();
                reap::settle(&Emulated { deadline: None }, &s.state, &s.status, found);
            }
        });
        let s = Arc::clone(&state);
        let late = thread::spawn(move || s.wait_by(&Emulated { deadline: None }));
        state.exit();
        early.join().expect("no model thread panics");
        assert_eq!(late.join().expect("no model thread panics"), Some(ExitStatus::Exited(7)));
        assert_eq!(state.reaped.load(Ordering::SeqCst), 1);
    });
}
