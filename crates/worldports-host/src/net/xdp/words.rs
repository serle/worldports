//! [`Words`]: one `AF_XDP` ring as it lies in a mapped region, at the offsets the kernel
//! answers (`XDP_MMAP_OFFSETS`).

use core::{
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};
use std::io;

use super::ring::Ring;

/// `XDP_RING_NEED_WAKEUP`, in a ring's flags word.
const NEED_WAKEUP: u32 = libc::XDP_RING_NEED_WAKEUP;

/// Where one ring's words and slots lie in its mapped region (`struct xdp_ring_offset`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RingOffsets {
    pub(crate) producer: u64,
    pub(crate) consumer: u64,
    pub(crate) desc: u64,
    pub(crate) flags: u64,
}

impl RingOffsets {
    /// The bytes of a region that holds a ring of `entries` entries of `entry` bytes each, or
    /// `None` past `usize`.
    pub(crate) fn region(&self, entries: u32, entry: usize) -> Option<usize> {
        usize::try_from(self.desc).ok()?.checked_add((entries as usize).checked_mul(entry)?)
    }
}

/// The four rings' offsets, from the bytes `getsockopt` of `XDP_MMAP_OFFSETS` wrote: rx, tx,
/// fill, completion (`struct xdp_mmap_offsets`). `None` for another length.
pub(crate) fn offsets_of(bytes: &[u8]) -> Option<[RingOffsets; 4]> {
    let (words, []) = bytes.as_chunks::<8>() else { return None };
    let words: &[[u8; 8]; 16] = words.try_into().ok()?;
    let word = |i: usize| u64::from_ne_bytes(words[i]);
    Some(core::array::from_fn(|r| RingOffsets {
        producer: word(r * 4),
        consumer: word(r * 4 + 1),
        desc: word(r * 4 + 2),
        flags: word(r * 4 + 3),
    }))
}

/// One ring in a mapped region: pointers to its three words and its first slot.
#[derive(Debug)]
pub(crate) struct Words<T> {
    producer: NonNull<AtomicU32>,
    consumer: NonNull<AtomicU32>,
    flags: NonNull<AtomicU32>,
    slots: NonNull<T>,
    entries: u32,
}

impl<T> Clone for Words<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Words<T> {}

impl<T: Copy> Words<T> {
    /// The ring of `entries` entries laid out at `at` inside the `len` bytes at `base`:
    /// `EINVAL` when `entries` is no power of two, or a word or the slots would lie outside
    /// the region or misaligned.
    ///
    /// # Safety
    /// `[base, base + len)` is mapped, readable and writable, shared with nothing but the
    /// other end of the ring, and stays so while the value or a copy of it is used.
    pub(crate) unsafe fn at(base: NonNull<u8>, len: usize, at: &RingOffsets, entries: u32) -> io::Result<Self> {
        let einval = || io::Error::from_raw_os_error(libc::EINVAL);
        if !entries.is_power_of_two() {
            return Err(einval());
        }
        let word = |offset: u64| -> io::Result<NonNull<AtomicU32>> {
            let offset = usize::try_from(offset).map_err(|_| einval())?;
            let end = offset.checked_add(size_of::<AtomicU32>()).ok_or_else(einval)?;
            // SAFETY: `offset` is inside the region (checked next, before any use).
            let p = unsafe { base.add(offset.min(len)) }.cast::<AtomicU32>();
            if end > len || !p.is_aligned() { Err(einval()) } else { Ok(p) }
        };
        let end = at.region(entries, size_of::<T>()).ok_or_else(einval)?;
        let desc = usize::try_from(at.desc).map_err(|_| einval())?;
        if end > len {
            return Err(einval());
        }
        // SAFETY: `desc` is at most `end`, inside the region.
        let slots = unsafe { base.add(desc) }.cast::<T>();
        if !slots.is_aligned() {
            return Err(einval());
        }
        Ok(Self {
            producer: word(at.producer)?,
            consumer: word(at.consumer)?,
            flags: word(at.flags)?,
            slots,
            entries,
        })
    }

    /// Returns whether the kernel asks for a kick (`XDP_RING_NEED_WAKEUP` in the flags word):
    /// a hint, loaded `Relaxed`.
    #[inline]
    pub(crate) fn needs_wakeup(&self) -> bool {
        // SAFETY: the flags word is inside the mapped region (`at`'s check and contract).
        unsafe { self.flags.as_ref() }.load(Ordering::Relaxed) & NEED_WAKEUP != 0
    }

    /// Sets or clears the kernel's request for a kick, as the kernel's end does.
    #[cfg(test)]
    pub(crate) fn set_needs_wakeup(&self, on: bool) {
        // SAFETY: as `needs_wakeup`.
        unsafe { self.flags.as_ref() }.store(if on { NEED_WAKEUP } else { 0 }, Ordering::Relaxed);
    }
}

// SAFETY: `entries` is a power of two fixed at `at`, which checked that the words and every
// slot below it lie inside the mapped region, aligned; the words are atomics, and a slot is
// read or written under the ring's protocol (`read`'s and `write`'s own contracts).
unsafe impl<T: Copy> Ring<T> for Words<T> {
    #[inline]
    fn entries(&self) -> u32 {
        self.entries
    }
    #[inline]
    fn producer(&self, order: Ordering) -> u32 {
        // SAFETY: the word is inside the mapped region (`at`'s check and contract).
        unsafe { self.producer.as_ref() }.load(order)
    }
    #[inline]
    fn set_producer(&self, v: u32, order: Ordering) {
        // SAFETY: as `producer`.
        unsafe { self.producer.as_ref() }.store(v, order);
    }
    #[inline]
    fn consumer(&self, order: Ordering) -> u32 {
        // SAFETY: as `producer`.
        unsafe { self.consumer.as_ref() }.load(order)
    }
    #[inline]
    fn set_consumer(&self, v: u32, order: Ordering) {
        // SAFETY: as `producer`.
        unsafe { self.consumer.as_ref() }.store(v, order);
    }
    #[inline]
    unsafe fn read(&self, index: u32) -> T {
        // SAFETY: `index` is below `entries` (the caller's contract), so the slot is inside the
        // region.
        let slot = unsafe { self.slots.add(index as usize) };
        // SAFETY: the slot is mapped and aligned (`at`), and the other end does not write it now
        // (the caller's contract).
        unsafe { slot.read() }
    }
    #[inline]
    unsafe fn write(&self, index: u32, v: T) {
        // SAFETY: as `read`: the slot is inside the region.
        let slot = unsafe { self.slots.add(index as usize) };
        // SAFETY: the slot is mapped and aligned, and the other end does not read it now (the
        // caller's contract).
        unsafe { slot.write(v) };
    }
}
