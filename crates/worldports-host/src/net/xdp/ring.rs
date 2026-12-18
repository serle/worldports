//! The program's two ends of an `AF_XDP` ring, written over a [`Ring`] so the same code runs on
//! the mapped ring, on one in ordinary memory under Miri, and on loom's words: [`Producing`],
//! its end of a ring it fills and the kernel reads (fill, tx), and [`Consuming`], its end of one
//! the kernel fills (rx, completion).
//!
//! A ring is two free-running `u32` indices, `producer` and `consumer`, and `entries` slots, a
//! power of two; slot `i & (entries - 1)` holds entry `i`. Each side writes one index and reads
//! the other. The orderings are the kernel's pairing (`xsk_queue.h`):
//! - the producer writes its entries, then stores `producer` with `Release`; the consumer loads
//!   `producer` with `Acquire` before it reads them;
//! - the consumer stores `consumer` with `Release` once it has read the entries before it; the
//!   producer loads `consumer` with `Acquire` before it writes one of those slots again.
//!
//! Each end keeps its own index and a copy of the other side's, and loads the shared word only
//! when the copy does not cover the burst: a burst that fits what is already known touches the
//! other side's cache line not at all.

use core::{
    marker::PhantomData,
    sync::atomic::Ordering::{self, Acquire, Relaxed, Release},
};

/// The memory of one ring: its two indices and its slots.
///
/// # Safety
/// `entries` is a power of two that never changes, and `read` and `write` are sound for every
/// `index` below it whenever their own contract holds.
pub(crate) unsafe trait Ring<T: Copy> {
    /// Returns the ring's entries.
    fn entries(&self) -> u32;
    /// Loads the producer's index.
    fn producer(&self, order: Ordering) -> u32;
    /// Stores the producer's index.
    fn set_producer(&self, v: u32, order: Ordering);
    /// Loads the consumer's index.
    fn consumer(&self, order: Ordering) -> u32;
    /// Stores the consumer's index.
    fn set_consumer(&self, v: u32, order: Ordering);
    /// Reads slot `index`.
    ///
    /// # Safety
    /// `index` is below `entries`, and the slot holds an entry the producer published and the
    /// caller, the one consumer, has not released.
    unsafe fn read(&self, index: u32) -> T;
    /// Writes slot `index`.
    ///
    /// # Safety
    /// `index` is below `entries`, and the slot is one the consumer has released, or never
    /// read, and the caller, the one producer, has not published.
    unsafe fn write(&self, index: u32, v: T);
}

/// The number of entries a burst over `n` items asks for.
#[inline]
fn wanted(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The program's end of a ring it fills.
#[derive(Debug)]
pub(crate) struct Producing<T, R> {
    ring: R,
    /// The next entry to write: what the ring's `producer` holds.
    producer: u32,
    /// The consumer's index as last loaded, plus `entries`: the entry the producer may not
    /// write.
    limit: u32,
    mask: u32,
    entry: PhantomData<T>,
}

impl<T: Copy, R: Ring<T>> Producing<T, R> {
    /// The producing end of `ring`, from where its indices stand.
    ///
    /// # Safety
    /// Nothing else stores the ring's `producer` or writes its slots while this end lives, and
    /// the consumer reads only entries published to it.
    pub(crate) unsafe fn new(ring: R) -> Self {
        let entries = ring.entries();
        Self {
            producer: ring.producer(Relaxed),
            limit: ring.consumer(Acquire).wrapping_add(entries),
            mask: entries - 1,
            ring,
            entry: PhantomData,
        }
    }

    /// Returns the ring.
    #[inline]
    pub(crate) const fn ring(&self) -> &R {
        &self.ring
    }

    /// Writes the first of `items` that fit and publishes them: how many. One `Acquire` load of
    /// the consumer's index when the room known does not cover `items`, one `Release` store.
    #[inline]
    pub(crate) fn push(&mut self, items: &[T]) -> usize {
        let want = wanted(items.len());
        let mut room = self.limit.wrapping_sub(self.producer);
        if room < want {
            self.limit = self.ring.consumer(Acquire).wrapping_add(self.mask.wrapping_add(1));
            // A consumer that follows the protocol leaves at most `entries` of room.
            room = self.limit.wrapping_sub(self.producer).min(self.mask.wrapping_add(1));
        }
        let n = room.min(want);
        if n == 0 {
            return 0;
        }
        for (i, item) in (0..n).zip(items) {
            // SAFETY: the index is masked below `entries`; the slot is one of the `room` the
            // consumer released (its index, loaded with `Acquire`, is past it) and this end,
            // the one producer (`new`'s contract), has not published.
            unsafe { self.ring.write(self.producer.wrapping_add(i) & self.mask, *item) };
        }
        self.producer = self.producer.wrapping_add(n);
        self.ring.set_producer(self.producer, Release);
        n as usize
    }
}

/// The program's end of a ring the kernel fills.
#[derive(Debug)]
pub(crate) struct Consuming<T, R> {
    ring: R,
    /// The next entry to read: what the ring's `consumer` holds.
    consumer: u32,
    /// The producer's index as last loaded, less `unwritten`.
    limit: u32,
    mask: u32,
    /// The entries the producer's index counts and the producer never wrote
    /// ([`discount_published`](Self::discount_published)).
    unwritten: u32,
    entry: PhantomData<T>,
}

impl<T: Copy, R: Ring<T>> Consuming<T, R> {
    /// The consuming end of `ring`, from where its indices stand.
    ///
    /// # Safety
    /// Nothing else stores the ring's `consumer` while this end lives, and the producer writes
    /// a slot only before it publishes it, and never one this end has not released.
    pub(crate) unsafe fn new(ring: R) -> Self {
        Self {
            consumer: ring.consumer(Relaxed),
            limit: ring.producer(Acquire),
            mask: ring.entries() - 1,
            unwritten: 0,
            ring,
            entry: PhantomData,
        }
    }

    /// Takes every entry published so far as one the producer counted and never wrote, and
    /// returns how many: from here on the producer's index is read less that number, and the
    /// slots are read from where this end stands. For a ring whose producer can have written
    /// nothing yet, on an end that has read nothing.
    ///
    /// The kernel's completion ring is one: the kernel writes a completion's slot at a count
    /// of its own and publishes by adding to the shared index, so a driver that adds
    /// completions of frames the socket never sent (the E810's, of the frames the queue's last
    /// zero-copy socket left in flight) leaves the index ahead of the slots for good.
    pub(crate) fn discount_published(&mut self) -> u32 {
        self.unwritten = self.ring.producer(Acquire).wrapping_sub(self.consumer);
        self.limit = self.consumer;
        self.unwritten
    }

    /// Reads the oldest entries into the start of `out` and releases them: how many. One
    /// `Acquire` load of the producer's index when the entries known do not fill `out`, one
    /// `Release` store.
    #[inline]
    pub(crate) fn pop(&mut self, out: &mut [T]) -> usize {
        let want = wanted(out.len());
        let mut ready = self.limit.wrapping_sub(self.consumer);
        if ready < want {
            self.limit = self.ring.producer(Acquire).wrapping_sub(self.unwritten);
            // A producer that follows the protocol publishes at most `entries` unread.
            ready = self.limit.wrapping_sub(self.consumer).min(self.mask.wrapping_add(1));
        }
        let n = ready.min(want);
        if n == 0 {
            return 0;
        }
        for (i, slot) in (0..n).zip(out) {
            // SAFETY: the index is masked below `entries`; the entry is one of the `ready` the
            // producer published (its index, loaded with `Acquire`, is past it) and this end,
            // the one consumer (`new`'s contract), has not released.
            *slot = unsafe { self.ring.read(self.consumer.wrapping_add(i) & self.mask) };
        }
        self.consumer = self.consumer.wrapping_add(n);
        self.ring.set_consumer(self.consumer, Release);
        n as usize
    }
}
