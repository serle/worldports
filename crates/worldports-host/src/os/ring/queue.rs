//! The two ends of a ring the program shares with the kernel, written over words so the loom
//! models run them with emulated ones: [`Producer`], the program's end of a ring it fills and the
//! kernel reads (the submission queue, a receive pool's buffer ring), and [`Consumer`], its end
//! of the one the kernel fills (the completion queue).
//!
//! The orderings are the kernel's pairing:
//! - the program writes an entry, then stores the tail with `Release`; the kernel loads the tail
//!   with `Acquire` (`smp_load_acquire`) before it reads the entry;
//! - the kernel stores the submission head with `Release` once it has read the entries before
//!   it; the program loads the head with `Acquire` before it writes one of them again;
//! - the kernel writes a completion, then stores the tail with `Release`; the program loads the
//!   tail with `Acquire` before it reads the completion, and stores the head with `Release` once
//!   it has, so the kernel's next write there follows the read;
//! - a submission thread going to sleep sets its flag, then looks at the tail once more; the
//!   program stores the tail, then looks at the flag. A `SeqCst` fence between each side's store
//!   and load makes one of them see the other's, so no entry waits on a thread that sleeps.

#[cfg(not(all(test, worldports_loom)))]
use core::sync::atomic::fence;
use core::sync::atomic::{
    AtomicU16, AtomicU32,
    Ordering::{self, Acquire, Relaxed, Release, SeqCst},
};

#[cfg(all(test, worldports_loom))]
use loom::sync::atomic::fence;

/// `IORING_SQ_NEED_WAKEUP`, in the submission queue's flags: the submission thread sleeps, or is
/// about to.
pub(super) const SQ_NEED_WAKEUP: u32 = 1 << 0;

/// A word the program shares with the kernel.
pub(crate) trait Shared<V: Copy> {
    /// Loads the word.
    fn load(&self, order: Ordering) -> V;
    /// Stores `v`.
    fn store(&self, v: V, order: Ordering);
}

impl Shared<u32> for AtomicU32 {
    #[inline(always)]
    fn load(&self, order: Ordering) -> u32 {
        Self::load(self, order)
    }
    #[inline(always)]
    fn store(&self, v: u32, order: Ordering) {
        Self::store(self, v, order);
    }
}

impl Shared<u16> for AtomicU16 {
    #[inline(always)]
    fn load(&self, order: Ordering) -> u16 {
        Self::load(self, order)
    }
    #[inline(always)]
    fn store(&self, v: u16, order: Ordering) {
        Self::store(self, v, order);
    }
}

/// The program's end of a ring it fills: its tail, published or not, and the ring's mask.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Producer {
    tail: u32,
    published: u32,
    mask: u32,
}

impl Producer {
    /// The end of a ring of `entries` entries, a power of two, starting at `tail`.
    pub(crate) const fn new(entries: u32, tail: u32) -> Self {
        Self {
            tail,
            published: tail,
            mask: entries - 1,
        }
    }

    /// Returns how many entries may be filled before the kernel's `head` frees more.
    #[inline]
    pub(crate) fn vacant(&self, head: &impl Shared<u32>) -> u32 {
        (self.mask + 1) - self.tail.wrapping_sub(head.load(Acquire))
    }

    /// Returns the index of the next entry to fill, and counts it filled (not yet published).
    /// The caller has checked it is vacant.
    #[inline]
    pub(crate) fn next(&mut self) -> u32 {
        let at = self.tail & self.mask;
        self.tail = self.tail.wrapping_add(1);
        at
    }

    /// Returns the ring's entries.
    #[inline]
    pub(crate) const fn entries(&self) -> u32 {
        self.mask + 1
    }

    /// Returns how many entries are published and not yet read past by the kernel's `head`.
    #[inline]
    pub(crate) fn pending(&self, head: &impl Shared<u32>) -> u32 {
        self.published.wrapping_sub(head.load(Acquire))
    }

    /// Returns the tail past every entry filled, published or not.
    pub(crate) const fn filled(&self) -> u32 {
        self.tail
    }

    /// Publishes every filled entry: stores the tail with `Release`, after the entries' writes.
    #[inline]
    pub(crate) fn publish(&mut self, tail: &impl Shared<u32>) {
        tail.store(self.tail, Release);
        self.published = self.tail;
    }

    /// Whether the ring's submission thread says it sleeps in `flags`, read after every entry
    /// published so far: if it does not, it will see them.
    #[inline]
    pub(crate) fn asleep(&self, flags: &impl Shared<u32>) -> bool {
        // Orders the tail's store before the flag's load; pairs with the kernel's full barrier
        // between its flag's store and its last look at the tail.
        fence(SeqCst);
        flags.load(Relaxed) & SQ_NEED_WAKEUP != 0
    }

    /// Publishes every filled entry through a 16-bit tail (a buffer ring's), as
    /// [`Producer::publish`] does.
    #[inline]
    pub(crate) fn publish16(&mut self, tail: &impl Shared<u16>) {
        #[expect(clippy::cast_possible_truncation, reason = "a buffer ring's tail is the low 16 bits, wrapping with it")]
        tail.store(self.tail as u16, Release);
        self.published = self.tail;
    }
}

/// The program's end of a ring the kernel fills: its head, and the ring's mask.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Consumer {
    head: u32,
    mask: u32,
}

impl Consumer {
    /// The end of a ring of `entries` entries, a power of two, starting at `head`.
    pub(crate) const fn new(entries: u32, head: u32) -> Self {
        Self { head, mask: entries - 1 }
    }

    /// Returns the index of the next entry the kernel has posted, if any: the tail loaded with
    /// `Acquire`, so the entry's bytes are seen.
    #[inline]
    pub(crate) fn peek(&self, tail: &impl Shared<u32>) -> Option<u32> {
        (tail.load(Acquire) != self.head).then_some(self.head & self.mask)
    }

    /// Returns how many entries the kernel has posted and the program not yet read: the tail
    /// loaded with `Acquire`.
    #[inline]
    pub(crate) fn ready(&self, tail: &impl Shared<u32>) -> u32 {
        tail.load(Acquire).wrapping_sub(self.head)
    }

    /// Returns the ring's entries.
    #[inline]
    pub(crate) const fn entries(&self) -> u32 {
        self.mask + 1
    }

    /// Returns the index of the entry `n` past the next one to read; the caller checked that
    /// [`Consumer::ready`] is above `n`.
    #[inline]
    pub(crate) const fn after(&self, n: u32) -> u32 {
        self.head.wrapping_add(n) & self.mask
    }

    /// Releases the entry [`Consumer::peek`] answered: stores the head with `Release`, after the
    /// entry's reads.
    #[inline]
    pub(crate) fn release(&mut self, head: &impl Shared<u32>) {
        self.head = self.head.wrapping_add(1);
        head.store(self.head, Release);
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};

    use super::{Consumer, Producer};

    #[test]
    fn a_producer_fills_until_the_kernels_head_frees_room_and_wraps() {
        let (head, tail) = (AtomicU32::new(u32::MAX - 1), AtomicU32::new(u32::MAX - 1));
        let mut p = Producer::new(4, u32::MAX - 1);
        let at: Vec<u32> = (0..4).map(|_| p.next()).collect();
        assert_eq!(at, [2, 3, 0, 1]);
        assert_eq!(p.vacant(&head), 0);
        assert_eq!(p.pending(&head), 0, "filled, not yet published");
        p.publish(&tail);
        assert_eq!((tail.load(Relaxed), p.pending(&head)), (2, 4));
        head.store(0, Relaxed);
        assert_eq!((p.vacant(&head), p.pending(&head)), (2, 2));
        assert_eq!(p.entries(), 4);
    }

    #[test]
    fn a_buffer_rings_tail_is_its_low_sixteen_bits() {
        let tail = AtomicU16::new(0);
        let mut p = Producer::new(2, 0xffff);
        let _ = p.next();
        p.publish16(&tail);
        assert_eq!(tail.load(Relaxed), 0);
    }

    #[test]
    fn a_consumer_sees_what_the_kernel_posted_and_hands_the_entry_back() {
        let (head, tail) = (AtomicU32::new(0), AtomicU32::new(0));
        let mut c = Consumer::new(2, 0);
        assert_eq!(c.peek(&tail), None);
        tail.store(3, Relaxed);
        assert_eq!(c.peek(&tail), Some(0));
        c.release(&head);
        assert_eq!((c.peek(&tail), head.load(Relaxed)), (Some(1), 1));
    }
}
