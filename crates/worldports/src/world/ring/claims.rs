//! A ring's claims, [`Slot`], [`FixedFile`] and [`Group`]: small values holding no pointer, each
//! naming something only its ring can reach. [`RingIdentity`] mints and reads them for a world's
//! own ring.

use core::{
    fmt,
    num::NonZeroU64,
    panic::Location,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use std::{io, process, thread};

use crate::world::hand_back::{Discard, sealed};

/// The next ring's identity.
static NEXT_RING: AtomicU64 = AtomicU64::new(1);
/// The `Slot` claims dropped in this process.
static LOST_SLOTS: AtomicU64 = AtomicU64::new(0);
/// The `FixedFile` claims dropped in this process.
static LOST_FIXED_FILES: AtomicU64 = AtomicU64::new(0);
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
pub struct Slot {
    index: u32,
    generation: u32,
    ring: NonZeroU64,
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Slot({}@{} of ring {})", self.index, self.generation, self.ring)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        lost(&LOST_SLOTS, "Slot", Location::caller());
    }
}

impl sealed::Sealed for Slot {
    #[track_caller]
    fn give_up(self) {
        lost(&LOST_SLOTS, "Slot", Location::caller());
        core::mem::forget(self);
    }
}
impl Discard for Slot {}

/// An index of a ring's fixed-file table: the index, its generation, the ring's identity, and the
/// registered descriptor's device number when it is a character device. Not `Clone`.
///
/// Every ring operation names its descriptor by one, so a descriptor closed and its number reused
/// cannot redirect a pushed operation. Give it back with `ring_unregister`; dropping one is a bug,
/// which panics in a debug build and in a release build keeps the entry, its descriptor open,
/// until the ring drops (counted by `RingStats::lost_fixed_files`).
#[must_use = "a fixed file is a claim: give it back with `ring_unregister`"]
pub struct FixedFile {
    index: u32,
    generation: u32,
    rdev: Option<u64>,
    ring: NonZeroU64,
}

impl fmt::Debug for FixedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FixedFile({}@{} of ring {})", self.index, self.generation, self.ring)
    }
}

impl Drop for FixedFile {
    fn drop(&mut self) {
        lost(&LOST_FIXED_FILES, "FixedFile", Location::caller());
    }
}

impl sealed::Sealed for FixedFile {
    #[track_caller]
    fn give_up(self) {
        lost(&LOST_FIXED_FILES, "FixedFile", Location::caller());
        core::mem::forget(self);
    }
}
impl Discard for FixedFile {}

/// A ring's receive pool: its buffer-group id and its ring's identity. `Copy`: a pool lives as
/// long as its ring.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Group {
    id: u16,
    ring: NonZeroU64,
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
/// use worldports::RingIdentity;
///
/// let ring = RingIdentity::new();
/// let slot = ring.slot(3, 1);
/// assert_eq!(ring.read_slot(&slot)?, (3, 1));
/// assert!(RingIdentity::new().read_slot(&slot).is_err()); // another ring's claim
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

    /// Returns a claim on slot `index` at lend generation `generation`.
    #[inline]
    pub const fn slot(&self, index: u32, generation: u32) -> Slot {
        Slot { index, generation, ring: self.id }
    }

    /// Returns a claim on fixed-file index `index` at generation `generation`, for a descriptor
    /// whose device number is `rdev` when it is a character device.
    #[inline]
    pub const fn fixed_file(&self, index: u32, generation: u32, rdev: Option<u64>) -> FixedFile {
        FixedFile {
            index,
            generation,
            rdev,
            ring: self.id,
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
    pub fn read_slot(&self, slot: &Slot) -> io::Result<(u32, u32)> {
        if slot.ring == self.id { Ok((slot.index, slot.generation)) } else { Err(foreign()) }
    }

    /// Returns `file`'s index, generation and device number.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a claim of another ring.
    #[inline]
    pub fn read_fixed_file(&self, file: &FixedFile) -> io::Result<(u32, u32, Option<u64>)> {
        if file.ring == self.id { Ok((file.index, file.generation, file.rdev)) } else { Err(foreign()) }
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

    /// Takes `slot` home: its index and lend generation, without the drop's panic.
    ///
    /// # Panics
    ///
    /// For a claim of another ring: the world checks a claim with [`RingIdentity::read_slot`]
    /// before it consumes the operation carrying it, so one reaching here is the world's bug.
    #[inline]
    #[track_caller]
    pub fn retire_slot(&self, slot: Slot) -> (u32, u32) {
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
    pub fn retire_fixed_file(&self, file: FixedFile) -> (u32, u32, Option<u64>) {
        assert!(file.ring == self.id, "`retire_fixed_file` was given {file:?}, a claim of another ring than {self:?}");
        let parts = (file.index, file.generation, file.rdev);
        core::mem::forget(file);
        parts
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
    use super::RingIdentity;

    #[test]
    fn a_claim_is_read_only_by_its_own_ring() {
        let ring = RingIdentity::new();
        let other = RingIdentity::new();
        let file = ring.fixed_file(2, 5, Some(0xee01));
        assert_eq!(ring.read_fixed_file(&file).unwrap(), (2, 5, Some(0xee01)));
        assert_eq!(other.read_fixed_file(&file).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(other.read_group(ring.group(0)).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(ring.retire_fixed_file(file), (2, 5, Some(0xee01)));
    }

    #[test]
    #[should_panic(expected = "a claim of another ring")]
    fn retiring_another_rings_claim_panics() {
        let ring = RingIdentity::new();
        let slot = RingIdentity::new().slot(0, 0);
        let _ = ring.retire_slot(slot);
    }

    #[test]
    fn a_dropped_claim_is_counted_and_panics_in_a_debug_build() {
        let ring = RingIdentity::new();
        let before = RingIdentity::lost_slots();
        let dropped = std::panic::catch_unwind(|| drop(ring.slot(1, 1)));
        assert_eq!(dropped.is_err(), cfg!(debug_assertions));
        assert!(RingIdentity::lost_slots() > before);
    }
}
