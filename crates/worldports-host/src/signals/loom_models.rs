//! loom models of the signal table: the properties of its TLA+ model, run over the algorithm's
//! own code with emulated words and an eventfd as a counter. The claim's `Release` and the
//! bump's `Acquire` are pinned here; `arm`'s `Release` is not, as loom orders each word's stores
//! as they are scheduled, so a handler's bump never reads a claim the reset has overwritten,
//! which the C++ model allows: that edge rests on the TLA+ model and the argument at `arm`. Run with
//! `RUSTFLAGS="--cfg worldports_loom" cargo test -p worldports-host --lib signals::loom_models`.

use core::sync::atomic::Ordering::{self, Acquire, Release};

use loom::{
    sync::{
        Arc,
        atomic::{AtomicI32, AtomicU64},
    },
    thread,
};

use super::table::{self, ARMED, FdWord, Slot, SlotWord, UNSET};
use crate::threads::{loom_models::Word, word::Word32};

impl SlotWord for AtomicU64 {
    fn load(&self, order: Ordering) -> u64 {
        Self::load(self, order)
    }
    fn store(&self, v: u64, order: Ordering) {
        Self::store(self, v, order);
    }
    fn compare_exchange(&self, current: u64, new: u64, success: Ordering, failure: Ordering) -> Result<u64, u64> {
        Self::compare_exchange(self, current, new, success, failure)
    }
}

impl FdWord for AtomicI32 {
    fn load(&self, order: Ordering) -> i32 {
        Self::load(self, order)
    }
    fn store(&self, v: i32, order: Ordering) {
        Self::store(self, v, order);
    }
}

/// The model's slots and its one eventfd per number (numbers 0 and 1), as counters.
struct Model {
    slots: [Slot<AtomicU64, AtomicI32>; 2],
    efds: [AtomicU64; 2],
}

impl Model {
    fn new() -> Arc<Self> {
        let slot = || Slot {
            word: AtomicU64::new(table::FREE),
            efd: AtomicI32::new(UNSET),
        };
        Arc::new(Self {
            slots: [slot(), slot()],
            efds: [AtomicU64::new(0), AtomicU64::new(0)],
        })
    }

    /// The handler's delivery of `sig`: a write adds one to the eventfd numbered as written; a
    /// write to any other number is a write into a descriptor the table does not own. Answers
    /// whether a claim was met.
    fn deliver(&self, sig: i32) -> bool {
        let mut rung = false;
        table::deliver(&self.slots, sig, |fd| {
            let efd = usize::try_from(fd).ok().and_then(|n| self.efds.get(n)).expect("the handler wrote a number the table never published");
            efd.fetch_add(1, Release);
            rung = true;
        });
        rung
    }

    /// A whole subscribe of `sig` with eventfd number `fd` made if the slot has none: reserve,
    /// publish, drain, claim. Answers the slot and its number.
    fn subscribe(&self, sig: i32, fd: i32, generation: u32) -> Option<(usize, i32)> {
        let i = table::reserve(&self.slots)?;
        let n = table::publish::<_, _, ()>(&self.slots[i], || Ok(fd)).expect("made");
        self.drain(n);
        table::claim(&self.slots[i], sig, generation);
        Some((i, n))
    }

    fn drain(&self, fd: i32) {
        self.efds[usize::try_from(fd).expect("published")].swap(0, Acquire);
    }

    fn readable(&self, fd: i32) -> bool {
        self.efds[usize::try_from(fd).expect("published")].load(Acquire) != 0
    }
}

/// A delivery racing a take is never stranded: the take counts it, or the eventfd is left
/// readable for it (drain before take; bump before write).
#[test]
fn a_delivery_racing_a_take_is_never_stranded() {
    loom::model(|| {
        let m = Model::new();
        let (i, fd) = m.subscribe(1, 0, 1).expect("a slot");
        let handler = {
            let m = Arc::clone(&m);
            thread::spawn(move || m.deliver(1))
        };
        m.drain(fd);
        let first = table::take(&m.slots[i], 1, 1);
        handler.join().expect("the handler");
        if first.is_none() {
            assert!(m.readable(fd), "a delivery counted with no readiness left");
            m.drain(fd);
            assert!(table::take(&m.slots[i], 1, 1).is_some(), "readable with nothing to take");
        }
    });
}

/// A handler that meets a claim reads the number its subscriber published, never `UNSET`:
/// the claim's `Release` and the bump's `Acquire` carry the publish to the handler's load.
/// Signals keep arriving until one meets the claim, so every delivery here races the subscribe.
#[test]
fn a_handler_writes_only_a_published_number() {
    loom::model(|| {
        let m = Model::new();
        let handler = {
            let m = Arc::clone(&m);
            thread::spawn(move || {
                while !m.deliver(1) {
                    thread::yield_now();
                }
            })
        };
        let (_, fd) = m.subscribe(1, 1, 1).expect("a slot");
        handler.join().expect("the handler");
        assert!(m.readable(fd), "the delivery that met the claim rang no eventfd");
    });
}

/// Two subscribers racing for one fresh slot never both publish: each ends with a slot whose
/// number it read, and a delivery wakes both.
#[test]
fn racing_subscribers_each_keep_their_number_and_both_wake() {
    loom::model(|| {
        let m = Model::new();
        let other = {
            let m = Arc::clone(&m);
            thread::spawn(move || m.subscribe(1, 1, 2))
        };
        let (i, fd) = m.subscribe(1, 0, 1).expect("a slot");
        let (j, gd) = other.join().expect("the other").expect("a slot");
        assert_ne!(i, j);
        assert_eq!(m.slots[i].efd.load(Acquire), fd);
        assert_eq!(m.slots[j].efd.load(Acquire), gd);
        m.deliver(1);
        assert!(m.readable(fd) && m.readable(gd), "a subscriber of the pair was not woken");
    });
}

/// A slot released and claimed for another signal while a delivery of the first runs never
/// counts that delivery for the new claim (check and bump in one compare-and-swap).
#[test]
fn a_delivery_never_reaches_a_claim_for_another_signal() {
    loom::model(|| {
        let m = Model::new();
        let (i, _) = m.subscribe(1, 0, 1).expect("a slot");
        let handler = {
            let m = Arc::clone(&m);
            thread::spawn(move || m.deliver(1))
        };
        table::release(&m.slots[i], 1, 1);
        let (j, _) = m.subscribe(2, 0, 2).expect("a slot");
        handler.join().expect("the handler");
        assert_eq!(table::take(&m.slots[j], 2, 2), None, "a delivery of signal 1 counted for signal 2");
    });
}

/// In a forked child, a handler racing the reset never writes the parent's number: it acts only
/// once the guard is re-armed, after the slots are cleared and the numbers forgotten.
#[test]
fn a_handler_in_a_forked_child_never_writes_an_inherited_number() {
    loom::model(|| {
        let m = Model::new();
        // The parent's claim, inherited: number 1 may now be the child's log.
        m.slots[0].efd.store(1, Release);
        table::claim(&m.slots[0], 1, 1);
        let guard = Arc::new(Word::default());
        let handler = {
            let (m, guard) = (Arc::clone(&m), Arc::clone(&guard));
            thread::spawn(move || {
                if guard.load(Acquire) == ARMED {
                    m.deliver(1);
                }
            })
        };
        table::arm(&*guard, &m.slots, thread::yield_now);
        handler.join().expect("the handler");
        assert_eq!(m.efds[1].load(Acquire), 0, "the child's handler wrote the parent's number");
    });
}
