//! A ring's claims, [`Slot`], [`FixedFile`], [`BufferIndex`] and [`Group`]: small values holding no pointer, each
//! naming something only its ring can reach. [`RingIdentity`] mints and reads them for a world's
//! own ring.

use core::{
    fmt,
    marker::PhantomData,
    num::NonZeroU64,
    panic::Location,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use std::{io, process, thread};

use super::{AnyThread, FixedSlice, RingIssuer, ZcrxBuf, ZcrxQueue};
use crate::world::{
    LocalOnly,
    hand_back::{Discard, sealed},
};

/// A ring's name, which every claim of the ring carries.
///
/// It is the number the ring's [`RingIdentity`] was minted with. `Copy`, `Eq` and `Hash`, so a
/// layer above can tell which ring a claim belongs to, and key its own tables by ring. Two rings
/// of one process never share a name, and a name is never reused in the process, even once its
/// ring is dropped. Names repeat across processes, a forked child's included: the child counts on
/// from the parent's count, as the parent does, so a table shared between processes keys by
/// process as well.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RingId(pub(super) NonZeroU64);

impl RingId {
    /// Returns the ring's number, as the claims' `Debug` forms show it.
    #[must_use]
    pub const fn number(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Debug for RingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RingId({})", self.0)
    }
}

/// The next ring's identity.
static NEXT_RING: AtomicU64 = AtomicU64::new(1);
/// The `Slot` claims dropped in this process.
static LOST_SLOTS: AtomicU64 = AtomicU64::new(0);
/// The `FixedFile` claims dropped in this process.
static LOST_FIXED_FILES: AtomicU64 = AtomicU64::new(0);
/// The `BufferIndex` claims dropped in this process.
static LOST_BUFFERS: AtomicU64 = AtomicU64::new(0);
/// The process that made the latest ring identity: a claim dropped in any other process (a
/// forked child, whose rings refuse every call) is counted, never a panic.
static MAKER: AtomicU32 = AtomicU32::new(0);

/// Counts one dropped claim of `what`, and in a debug build panics at `at` unless the thread is
/// already panicking or the process did not make the latest ring.
#[cold]
#[inline(never)]
fn lost(count: &AtomicU64, what: &str, at: &Location<'_>) {
    // Relaxed: a count read only for statistics; it orders nothing.
    count.fetch_add(1, Ordering::Relaxed);
    if cfg!(debug_assertions) && !thread::panicking() && MAKER.load(Ordering::Relaxed) == process::id() {
        panic!("a `{what}` claim was dropped at {at}: give it back to its ring");
    }
}

/// The error of a claim another ring made, or a ring since dropped.
#[cold]
#[inline(never)]
fn foreign() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "a claim of another ring")
}

/// A slot of a ring's memory lent to the program: the slot's index, its lend generation and its
/// ring's identity, and no pointer. Not `Clone`.
///
/// Its bytes are reached only through its ring's calls (`ring_fill`, `ring_slot_bytes_mut`), so a
/// claim kept past its ring reaches nothing. Give it back with `ring_give_back`, or push it in an
/// operation; dropping one is a bug, which panics in a debug build and in a release build loses
/// the slot until the ring drops (counted by `RingStats::lost_slots`).
#[must_use = "a slot is a claim: push it in an operation or give it back with `ring_give_back`"]
pub struct Slot<I: RingIssuer = AnyThread> {
    index: u32,
    generation: u32,
    ring: NonZeroU64,
    /// The ring's issuer: on a single-issuer ring the claim stays on its thread.
    issuer: PhantomData<I>,
}

impl<I: RingIssuer> Slot<I> {
    /// Returns the name of the ring that lent the slot.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }
}

impl<I: RingIssuer> fmt::Debug for Slot<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Slot({}@{} of ring {})", self.index, self.generation, self.ring)
    }
}

impl<I: RingIssuer> Drop for Slot<I> {
    fn drop(&mut self) {
        lost(&LOST_SLOTS, "Slot", Location::caller());
    }
}

impl<I: RingIssuer> sealed::Sealed for Slot<I> {
    #[track_caller]
    fn give_up(self) {
        lost(&LOST_SLOTS, "Slot", Location::caller());
        core::mem::forget(self);
    }
}
impl<I: RingIssuer> Discard for Slot<I> {}

/// An index of a ring's fixed-file table: the index, its generation, the ring's identity, and the
/// registered descriptor's device number when it is a character device. Not `Clone`.
///
/// Every ring operation names its descriptor by one, so a descriptor closed and its number reused
/// cannot redirect a pushed operation. Give it back with `ring_unregister`; dropping one is a bug,
/// which panics in a debug build and in a release build keeps the entry, its descriptor open,
/// until the ring drops (counted by `RingStats::lost_fixed_files`).
#[must_use = "a fixed file is a claim: give it back with `ring_unregister`"]
pub struct FixedFile<I: RingIssuer = AnyThread> {
    index: u32,
    generation: u32,
    rdev: Option<u64>,
    ring: NonZeroU64,
    /// The ring's issuer: on a single-issuer ring the claim stays on its thread.
    issuer: PhantomData<I>,
}

impl<I: RingIssuer> FixedFile<I> {
    /// Returns the name of the ring whose table holds the entry.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }
}

impl<I: RingIssuer> fmt::Debug for FixedFile<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FixedFile({}@{} of ring {})", self.index, self.generation, self.ring)
    }
}

impl<I: RingIssuer> Drop for FixedFile<I> {
    fn drop(&mut self) {
        lost(&LOST_FIXED_FILES, "FixedFile", Location::caller());
    }
}

impl<I: RingIssuer> sealed::Sealed for FixedFile<I> {
    #[track_caller]
    fn give_up(self) {
        lost(&LOST_FIXED_FILES, "FixedFile", Location::caller());
        core::mem::forget(self);
    }
}
impl<I: RingIssuer> Discard for FixedFile<I> {}

/// A caller's range registered in a ring's buffer table.
///
/// It holds the entry's index, its generation, the ring's identity, and the range's address (as a
/// number, for alignment checks) and length. No pointer. Not `Clone`.
///
/// Made by [`Os::ring_register_buffer`](crate::Os::ring_register_buffer), whose promise keeps the
/// range the kernel's until [`Os::ring_unregister_buffer`](crate::Os::ring_unregister_buffer)
/// takes the claim back. Fixed reads and writes name parts of it through
/// [`FixedSlice`](super::FixedSlice)s. Dropping one is a bug, which panics in a debug build and
/// in a release build keeps the range the kernel's for good (counted by
/// `RingStats::lost_buffers`).
#[must_use = "a registered range is a claim: give it back with `ring_unregister_buffer`"]
pub struct BufferIndex {
    pub(super) index: u32,
    pub(super) generation: u32,
    pub(super) ring: NonZeroU64,
    pub(super) addr: usize,
    pub(super) len: usize,
}

impl BufferIndex {
    /// Returns the registered range's length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns whether the registered range is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the name of the ring whose buffer table holds the range.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }
}

impl fmt::Debug for BufferIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BufferIndex({}@{} of {} bytes, ring {})", self.index, self.generation, self.len, self.ring)
    }
}

impl Drop for BufferIndex {
    fn drop(&mut self) {
        lost(&LOST_BUFFERS, "BufferIndex", Location::caller());
    }
}

impl sealed::Sealed for BufferIndex {
    #[track_caller]
    fn give_up(self) {
        lost(&LOST_BUFFERS, "BufferIndex", Location::caller());
        core::mem::forget(self);
    }
}
impl Discard for BufferIndex {}

/// A registered range given back and still pinned: what
/// [`Os::ring_unregister_buffer`](crate::Os::ring_unregister_buffer) answers, to ask whether the
/// kernel has dropped its pages yet.
///
/// It names the entry's index, the generation it was registered at, and the ring. `Copy`: it is a
/// name, not a claim, and asking after a release already seen answers `true` again.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferRelease {
    index: u32,
    generation: u32,
    ring: NonZeroU64,
}

impl BufferRelease {
    /// Returns the buffer-table index of the entry given back.
    #[must_use]
    pub const fn index(&self) -> u32 {
        self.index
    }

    /// Returns the name of the ring the entry was given back to.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }
}

impl fmt::Debug for BufferRelease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BufferRelease({}@{}, ring {})", self.index, self.generation, self.ring)
    }
}

/// A ring's receive pool: its buffer-group id and its ring's identity. `Copy`: a pool lives as
/// long as its ring.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Group {
    id: u16,
    ring: NonZeroU64,
}

impl Group {
    /// Returns the name of the ring that holds the pool.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }
}

impl fmt::Debug for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Group({} of ring {})", self.id, self.ring)
    }
}

/// One ring's identity, made by the ring's implementor and kept inside the ring: it mints the
/// ring's claims, reads them back, and retires them without the drop's panic. Not `Clone`.
///
/// Its id is process-wide and never reused, so another ring's claim, or a claim of a ring since
/// dropped, is refused by every read. Minting is safe: a claim minted here is accepted only by the
/// ring holding this identity, whose own state (a slot's lend generation, a table index's
/// generation) refuses a stale copy.
///
/// ```
/// use worldports::{AnyThread, RingIdentity};
///
/// let ring = RingIdentity::new();
/// let slot = ring.slot::<AnyThread>(3, 1); // the issuer of the ring that mints it
/// assert_eq!(ring.read_slot(&slot)?, (3, 1));
/// assert!(RingIdentity::new().read_slot(&slot).is_err()); // another ring's claim
/// assert_eq!(slot.ring(), ring.id()); // the ring a claim belongs to
/// assert_ne!(RingIdentity::new().id(), ring.id());
/// assert_eq!(ring.retire_slot(slot), (3, 1)); // home without the drop's panic
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct RingIdentity {
    id: NonZeroU64,
}

impl fmt::Debug for RingIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RingIdentity({})", self.id)
    }
}

impl Default for RingIdentity {
    fn default() -> Self {
        Self::new()
    }
}

impl RingIdentity {
    /// Returns the ring's name, which each claim it mints carries ([`BufferIndex::ring`] and the
    /// like).
    #[must_use]
    pub const fn id(&self) -> RingId {
        RingId(self.id)
    }

    /// Returns a new identity, never handed out before in this process.
    #[must_use]
    pub fn new() -> Self {
        // Relaxed: the counter orders nothing but itself, and `fetch_add` hands each value out once.
        let id = NEXT_RING.fetch_add(1, Ordering::Relaxed);
        MAKER.store(process::id(), Ordering::Relaxed);
        Self {
            id: NonZeroU64::new(id).unwrap_or_else(|| unreachable!("2^64 rings are never made")),
        }
    }

    /// Returns a claim on slot `index` at lend generation `generation`, of issuer `I`: the ring's
    /// own, so that a single-issuer ring's claims stay on its thread.
    #[inline]
    pub const fn slot<I: RingIssuer>(&self, index: u32, generation: u32) -> Slot<I> {
        Slot {
            index,
            generation,
            ring: self.id,
            issuer: PhantomData,
        }
    }

    /// Returns a claim on fixed-file index `index` at generation `generation`, for a descriptor
    /// whose device number is `rdev` when it is a character device.
    #[inline]
    pub const fn fixed_file<I: RingIssuer>(&self, index: u32, generation: u32, rdev: Option<u64>) -> FixedFile<I> {
        FixedFile {
            index,
            generation,
            rdev,
            ring: self.id,
            issuer: PhantomData,
        }
    }

    /// Returns a claim on buffer-table entry `index` at generation `generation`, for the range of
    /// `len` bytes at address `addr`.
    #[inline]
    pub const fn buffer(&self, index: u32, generation: u32, addr: usize, len: usize) -> BufferIndex {
        BufferIndex {
            index,
            generation,
            ring: self.id,
            addr,
            len,
        }
    }

    /// Returns the release of buffer-table entry `index`'s registration at `generation`: what a
    /// world's `ring_unregister_buffer` answers.
    #[inline]
    #[must_use]
    pub const fn release(&self, index: u32, generation: u32) -> BufferRelease {
        BufferRelease { index, generation, ring: self.id }
    }

    /// Returns `release`'s entry index and the generation it was registered at.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a release of another ring.
    #[inline]
    pub fn read_release(&self, release: &BufferRelease) -> io::Result<(u32, u32)> {
        if release.ring == self.id { Ok((release.index, release.generation)) } else { Err(foreign()) }
    }

    /// Returns a slice of buffer-table entry `index` at `generation`: `len` bytes from `offset`
    /// inside it, for file offsets aligned to `offset_align`. What a world's completion hands
    /// back for a fixed read or write.
    #[inline]
    pub const fn fixed_slice(&self, index: u32, generation: u32, offset: usize, len: u32, offset_align: u32) -> FixedSlice {
        FixedSlice {
            ring: self.id,
            index,
            generation,
            offset,
            len,
            offset_align,
        }
    }

    /// Returns receive pool `id`.
    #[inline]
    #[must_use]
    pub const fn group(&self, id: u16) -> Group {
        Group { id, ring: self.id }
    }

    /// Returns `slot`'s index and lend generation.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a claim of another ring.
    #[inline]
    pub fn read_slot<I: RingIssuer>(&self, slot: &Slot<I>) -> io::Result<(u32, u32)> {
        if slot.ring == self.id { Ok((slot.index, slot.generation)) } else { Err(foreign()) }
    }

    /// Returns `file`'s index, generation and device number.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a claim of another ring.
    #[inline]
    pub fn read_fixed_file<I: RingIssuer>(&self, file: &FixedFile<I>) -> io::Result<(u32, u32, Option<u64>)> {
        if file.ring == self.id { Ok((file.index, file.generation, file.rdev)) } else { Err(foreign()) }
    }

    /// Returns `buffer`'s entry index and generation.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a claim of another ring.
    #[inline]
    pub fn read_buffer(&self, buffer: &BufferIndex) -> io::Result<(u32, u32)> {
        if buffer.ring == self.id { Ok((buffer.index, buffer.generation)) } else { Err(foreign()) }
    }

    /// Returns `slice`'s entry index, generation, offset inside the entry and length.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a slice of another ring.
    #[inline]
    pub fn read_fixed_slice(&self, slice: &FixedSlice) -> io::Result<(u32, u32, usize, u32)> {
        if slice.ring == self.id {
            Ok((slice.index, slice.generation, slice.offset, slice.len))
        } else {
            Err(foreign())
        }
    }

    /// Returns `group`'s buffer-group id.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a pool of another ring.
    #[inline]
    pub fn read_group(&self, group: Group) -> io::Result<u16> {
        if group.ring == self.id { Ok(group.id) } else { Err(foreign()) }
    }

    /// Returns zero-copy receive queue `id`, the kernel's id for its registration.
    #[inline]
    #[must_use]
    pub const fn zcrx_queue(&self, id: u32) -> ZcrxQueue {
        ZcrxQueue {
            ring: self.id,
            id,
            local: LocalOnly::new(),
        }
    }

    /// Returns `queue`'s registration id.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a queue of another ring.
    #[inline]
    pub fn read_zcrx_queue(&self, queue: &ZcrxQueue) -> io::Result<u32> {
        if queue.ring == self.id { Ok(queue.id) } else { Err(foreign()) }
    }

    /// Returns a buffer of zero-copy receive queue `queue`: `len` bytes at `offset` in its area.
    /// What a world's receive completion lends.
    #[inline]
    pub const fn zcrx_buf(&self, queue: u32, offset: u64, len: u32) -> ZcrxBuf {
        ZcrxBuf {
            ring: self.id,
            queue,
            offset,
            len,
            local: LocalOnly::new(),
        }
    }

    /// Returns `buf`'s queue, offset and length.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a buffer of another ring.
    #[inline]
    pub fn read_zcrx_buf(&self, buf: &ZcrxBuf) -> io::Result<(u32, u64, u32)> {
        if buf.ring == self.id { Ok((buf.queue, buf.offset, buf.len)) } else { Err(foreign()) }
    }

    /// Takes `slot` home: its index and lend generation, without the drop's panic.
    ///
    /// # Panics
    ///
    /// For a claim of another ring: the world checks a claim with [`RingIdentity::read_slot`]
    /// before it consumes the operation carrying it, so one reaching here is the world's bug.
    #[inline]
    #[track_caller]
    pub fn retire_slot<I: RingIssuer>(&self, slot: Slot<I>) -> (u32, u32) {
        assert!(slot.ring == self.id, "`retire_slot` was given {slot:?}, a claim of another ring than {self:?}");
        let parts = (slot.index, slot.generation);
        core::mem::forget(slot);
        parts
    }

    /// Takes `file` home: its index, generation and device number, without the drop's panic.
    ///
    /// # Panics
    ///
    /// For a claim of another ring, as [`RingIdentity::retire_slot`].
    #[inline]
    #[track_caller]
    pub fn retire_fixed_file<I: RingIssuer>(&self, file: FixedFile<I>) -> (u32, u32, Option<u64>) {
        assert!(file.ring == self.id, "`retire_fixed_file` was given {file:?}, a claim of another ring than {self:?}");
        let parts = (file.index, file.generation, file.rdev);
        core::mem::forget(file);
        parts
    }

    /// Takes `buffer` home: its entry index and generation, without the drop's panic.
    ///
    /// # Panics
    ///
    /// For a claim of another ring, as [`RingIdentity::retire_slot`].
    #[inline]
    #[track_caller]
    pub fn retire_buffer(&self, buffer: BufferIndex) -> (u32, u32) {
        assert!(buffer.ring == self.id, "`retire_buffer` was given {buffer:?}, a claim of another ring than {self:?}");
        let parts = (buffer.index, buffer.generation);
        core::mem::forget(buffer);
        parts
    }

    /// Returns how many `BufferIndex` claims were dropped in this process: a world's
    /// `RingStats::lost_buffers`.
    #[must_use]
    pub fn lost_buffers() -> u64 {
        LOST_BUFFERS.load(Ordering::Relaxed)
    }

    /// Returns how many `Slot` claims were dropped in this process: a world's
    /// `RingStats::lost_slots`.
    #[must_use]
    pub fn lost_slots() -> u64 {
        LOST_SLOTS.load(Ordering::Relaxed)
    }

    /// Returns how many `FixedFile` claims were dropped in this process: a world's
    /// `RingStats::lost_fixed_files`.
    #[must_use]
    pub fn lost_fixed_files() -> u64 {
        LOST_FIXED_FILES.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::{AnyThread, RingIdentity};

    #[test]
    fn a_claim_is_read_only_by_its_own_ring() {
        let ring = RingIdentity::new();
        let other = RingIdentity::new();
        let file = ring.fixed_file::<AnyThread>(2, 5, Some(0xee01));
        assert_eq!(ring.read_fixed_file(&file).unwrap(), (2, 5, Some(0xee01)));
        assert_eq!(other.read_fixed_file(&file).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(other.read_group(ring.group(0)).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(ring.retire_fixed_file(file), (2, 5, Some(0xee01)));
    }

    #[test]
    #[should_panic(expected = "a claim of another ring")]
    fn retiring_another_rings_claim_panics() {
        let ring = RingIdentity::new();
        let slot = RingIdentity::new().slot::<AnyThread>(0, 0);
        let _ = ring.retire_slot(slot);
    }

    #[test]
    fn a_dropped_claim_is_counted_and_panics_in_a_debug_build() {
        let ring = RingIdentity::new();
        let before = RingIdentity::lost_slots();
        let dropped = std::panic::catch_unwind(|| drop(ring.slot::<AnyThread>(1, 1)));
        assert_eq!(dropped.is_err(), cfg!(debug_assertions));
        assert!(RingIdentity::lost_slots() > before);
    }
}
