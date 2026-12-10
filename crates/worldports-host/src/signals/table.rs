//! The signal table's algorithm: slots a subscription claims and a handler bumps, and the guard a
//! forked child resets. Written over words, so the loom models run it over emulated ones.
//!
//! A slot's word is free, reserved, or claimed for one signal under one generation with a count
//! of deliveries not yet taken. A claim is four steps: reserve, publish the slot's eventfd if it
//! has none, drain it, claim. The handler checks and bumps in one compare-and-swap, then reads
//! the eventfd number and writes it. A take drains, then takes the count.

use core::{
    num::NonZeroU32,
    sync::atomic::{
        AtomicI32, AtomicU64,
        Ordering::{self, AcqRel, Acquire, Relaxed, Release},
    },
};

use crate::threads::word::Word32;

/// A slot nobody holds.
pub(crate) const FREE: u64 = 0;
/// A slot a subscriber holds while it publishes and drains; a handler passes it by.
pub(crate) const RESERVED: u64 = 1;
/// The tag of a claimed slot's word.
const CLAIMED: u64 = 2;
/// The bits of a claimed word's generation.
const GEN_MASK: u32 = 0x7f_ffff;
/// An eventfd number not yet published.
pub(crate) const UNSET: i32 = -1;

/// The guard word in a forked child, until the child's first use: the kernel wiped it.
pub(crate) const UNARMED: u32 = 0;
/// The guard word while the table is this process's: the handler acts.
pub(crate) const ARMED: u32 = 1;
/// The guard word while one thread resets the table; the others wait.
pub(crate) const RESETTING: u32 = 2;

/// The word of a slot claimed for `sig` under generation `gen`, with `count` deliveries.
pub(crate) const fn claimed(sig: i32, generation: u32, count: u32) -> u64 {
    CLAIMED | (signal_bits(sig) << 2) | (((generation & GEN_MASK) as u64) << 9) | ((count as u64) << 32)
}

/// The seven bits a claimed word holds of signal `sig`, 1 to 64.
const fn signal_bits(sig: i32) -> u64 {
    (sig.cast_unsigned() & 0x7f) as u64
}

/// Whether `word` is claimed for `sig`.
const fn claimed_for(word: u64, sig: i32) -> bool {
    word & 3 == CLAIMED && (word >> 2) & 0x7f == signal_bits(sig)
}

/// Whether `word` is the claim `(sig, gen)`, whatever its count.
const fn is_claim(word: u64, sig: i32, generation: u32) -> bool {
    word & 0xffff_ffff == claimed(sig, generation, 0)
}

/// A slot's word, as the table and the loom models hold it.
pub(crate) trait SlotWord {
    /// Loads the word.
    fn load(&self, order: Ordering) -> u64;
    /// Stores `v`.
    fn store(&self, v: u64, order: Ordering);
    /// Compares and swaps, as `AtomicU64::compare_exchange`.
    fn compare_exchange(&self, current: u64, new: u64, success: Ordering, failure: Ordering) -> Result<u64, u64>;
}

/// A slot's eventfd number.
pub(crate) trait FdWord {
    /// Loads the number.
    fn load(&self, order: Ordering) -> i32;
    /// Stores `v`.
    fn store(&self, v: i32, order: Ordering);
}

impl SlotWord for AtomicU64 {
    #[inline]
    fn load(&self, order: Ordering) -> u64 {
        Self::load(self, order)
    }
    #[inline]
    fn store(&self, v: u64, order: Ordering) {
        Self::store(self, v, order);
    }
    #[inline]
    fn compare_exchange(&self, current: u64, new: u64, success: Ordering, failure: Ordering) -> Result<u64, u64> {
        Self::compare_exchange(self, current, new, success, failure)
    }
}

impl FdWord for AtomicI32 {
    #[inline]
    fn load(&self, order: Ordering) -> i32 {
        Self::load(self, order)
    }
    #[inline]
    fn store(&self, v: i32, order: Ordering) {
        Self::store(self, v, order);
    }
}

/// One slot: its word and its eventfd's number.
pub(crate) struct Slot<W, F> {
    /// Free, reserved, or a claim and its count.
    pub(crate) word: W,
    /// The slot's eventfd, published once by a reserver and never changed in this process.
    pub(crate) efd: F,
}

impl Slot<AtomicU64, AtomicI32> {
    /// A free slot with no eventfd.
    pub(crate) const fn empty() -> Self {
        Self {
            word: AtomicU64::new(FREE),
            efd: AtomicI32::new(UNSET),
        }
    }
}

/// The handler's work for one delivery of `sig`: each slot claimed for it gains one, then its
/// eventfd is rung. The check and the bump are one compare-and-swap; the number is read only
/// after the bump, which succeeds only on a claim, and every claim follows its publish.
pub(crate) fn deliver<W: SlotWord, F: FdWord>(slots: &[Slot<W, F>], sig: i32, mut ring: impl FnMut(i32)) {
    for slot in slots {
        let mut word = slot.word.load(Relaxed);
        while claimed_for(word, sig) {
            let count = (word >> 32) as u32;
            let bumped = (word & 0xffff_ffff) | (u64::from(count.saturating_add(1)) << 32);
            match slot.word.compare_exchange(word, bumped, AcqRel, Relaxed) {
                Ok(_) => {
                    // Relaxed: the bump's `Acquire` read the claim's `Release`, which follows the
                    // publish, so the number is seen.
                    ring(slot.efd.load(Relaxed));
                    break;
                }
                Err(now) => word = now,
            }
        }
    }
}

/// Reserves a free slot: its index, or `None` when every slot is held.
pub(crate) fn reserve<W: SlotWord, F>(slots: &[Slot<W, F>]) -> Option<usize> {
    slots
        .iter()
        .position(|s| s.word.load(Relaxed) == FREE && s.word.compare_exchange(FREE, RESERVED, Acquire, Relaxed).is_ok())
}

/// The reserved slot's eventfd, made by `make` and published if it has none. Only the reserver
/// publishes, so a published number is never overwritten.
pub(crate) fn publish<W, F: FdWord, E>(slot: &Slot<W, F>, make: impl FnOnce() -> Result<i32, E>) -> Result<i32, E> {
    // Relaxed, load and store: the word carries the number. A reserver's `Acquire` reads the
    // `Release` that freed the slot, after any earlier publish; a handler's bump reads the claim.
    match slot.efd.load(Relaxed) {
        UNSET => {
            let fd = make()?;
            slot.efd.store(fd, Relaxed);
            Ok(fd)
        }
        fd => Ok(fd),
    }
}

/// Claims the reserved, drained slot for `sig` under `generation`, with no delivery counted.
pub(crate) fn claim<W: SlotWord, F>(slot: &Slot<W, F>, sig: i32, generation: u32) {
    slot.word.store(claimed(sig, generation, 0), Release);
}

/// Gives a reserved slot back, unclaimed: its subscribe failed.
pub(crate) fn unreserve<W: SlotWord, F>(slot: &Slot<W, F>) {
    slot.word.store(FREE, Release);
}

/// Takes the claim's count, after the caller drained the eventfd: `None` when it is zero.
pub(crate) fn take<W: SlotWord, F>(slot: &Slot<W, F>, sig: i32, generation: u32) -> Option<NonZeroU32> {
    let mut word = slot.word.load(Acquire);
    loop {
        if !is_claim(word, sig, generation) {
            return None;
        }
        let count = NonZeroU32::new((word >> 32) as u32)?;
        match slot.word.compare_exchange(word, word & 0xffff_ffff, AcqRel, Acquire) {
            Ok(_) => return Some(count),
            Err(now) => word = now,
        }
    }
}

/// Frees the claim `(sig, generation)`, whatever its count; the eventfd stays published.
pub(crate) fn release<W: SlotWord, F>(slot: &Slot<W, F>, sig: i32, generation: u32) {
    let mut word = slot.word.load(Relaxed);
    while is_claim(word, sig, generation) {
        match slot.word.compare_exchange(word, FREE, Release, Relaxed) {
            Ok(_) => return,
            Err(now) => word = now,
        }
    }
}

/// Makes the table this process's before a subscription uses it: in a forked child the first
/// caller clears every slot and forgets every eventfd number (never closing one, which the
/// child may have reused), then re-arms the guard last; a caller arriving meanwhile runs
/// `pause` until the guard is armed.
pub(crate) fn arm<W: SlotWord, F: FdWord>(guard: &impl Word32, slots: &[Slot<W, F>], mut pause: impl FnMut()) {
    loop {
        match guard.load(Acquire) {
            ARMED => return,
            UNARMED if guard.compare_exchange(UNARMED, RESETTING, Acquire, Relaxed).is_ok() => {
                for slot in slots {
                    slot.word.store(FREE, Relaxed);
                }
                for slot in slots {
                    slot.efd.store(UNSET, Relaxed);
                }
                // Release: a handler that reads `ARMED` with `Acquire` sees the cleared slots, so
                // its bump can never read an inherited claim and ring the parent's number.
                guard.swap(ARMED, Release);
                return;
            }
            _ => pause(),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
    use std::vec::Vec;

    use super::{ARMED, FREE, RESERVED, Slot, UNSET, arm, claim, claimed, deliver, publish, release, reserve, take, unreserve};

    fn table() -> [Slot<AtomicU64, AtomicI32>; 3] {
        [const { Slot::empty() }; 3]
    }

    #[test]
    fn a_claim_counts_its_signal_only_and_rings_its_eventfd() {
        let slots = table();
        let a = reserve(&slots).expect("a free slot");
        assert_eq!(publish::<_, _, ()>(&slots[a], || Ok(40)), Ok(40));
        claim(&slots[a], 15, 7);
        let mut rung = Vec::new();
        deliver(&slots, 1, |fd| rung.push(fd));
        assert!(rung.is_empty());
        deliver(&slots, 15, |fd| rung.push(fd));
        deliver(&slots, 15, |fd| rung.push(fd));
        assert_eq!(rung, [40, 40]);
        assert_eq!(take(&slots[a], 15, 7).map(|n| n.get()), Some(2));
        assert_eq!(take(&slots[a], 15, 7), None);
    }

    #[test]
    fn a_reserved_slot_is_passed_by_and_a_published_number_kept() {
        let slots = table();
        let a = reserve(&slots).expect("a free slot");
        assert_eq!(slots[a].word.load(Relaxed), RESERVED);
        let mut rung = 0;
        deliver(&slots, 15, |_| rung += 1);
        assert_eq!(rung, 0);
        publish::<_, _, ()>(&slots[a], || Ok(9)).expect("made");
        unreserve(&slots[a]);
        let b = reserve(&slots).expect("the same slot");
        assert_eq!(b, a);
        assert_eq!(publish::<_, _, ()>(&slots[b], || panic!("published already")), Ok(9));
    }

    #[test]
    fn a_release_frees_only_its_own_claim() {
        let slots = table();
        let a = reserve(&slots).expect("a free slot");
        claim(&slots[a], 10, 1);
        release(&slots[a], 10, 2);
        assert_eq!(slots[a].word.load(Relaxed), claimed(10, 1, 0));
        deliver(&slots, 10, |_| {});
        release(&slots[a], 10, 1);
        assert_eq!(slots[a].word.load(Relaxed), FREE);
    }

    #[test]
    fn a_full_table_reserves_nothing() {
        let slots = table();
        for _ in 0..3 {
            reserve(&slots).expect("a free slot");
        }
        assert_eq!(reserve(&slots), None);
    }

    #[test]
    fn arming_clears_every_claim_and_forgets_every_number() {
        let slots = table();
        let a = reserve(&slots).expect("a free slot");
        publish::<_, _, ()>(&slots[a], || Ok(5)).expect("made");
        claim(&slots[a], 1, 1);
        let guard = AtomicU32::new(0);
        arm(&guard, &slots, || panic!("no other thread"));
        assert_eq!(guard.load(Relaxed), ARMED);
        assert_eq!(slots[a].word.load(Relaxed), FREE);
        assert_eq!(slots[a].efd.load(Relaxed), UNSET);
        arm(&guard, &slots, || panic!("armed already"));
    }

    #[test]
    fn a_count_saturates() {
        let slots = table();
        let a = reserve(&slots).expect("a free slot");
        slots[a].word.store(claimed(2, 3, u32::MAX), Relaxed);
        deliver(&slots, 2, |_| {});
        assert_eq!(take(&slots[a], 2, 3).map(|n| n.get()), Some(u32::MAX));
    }
}
