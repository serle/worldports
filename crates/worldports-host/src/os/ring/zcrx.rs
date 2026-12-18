//! A single-issuer ring's zero-copy receive queues: the registration of an interface queue with
//! its area and refill ring, a lent buffer's bytes, and the refill that gives it back.

use core::{
    ptr::{self, NonNull},
    sync::atomic::{AtomicU32, Ordering},
};
use std::{io, os::fd::AsFd};

use super::{RingCore, made::pages};
use crate::{
    Kernel,
    linux::os::{ZcrxAreaRequest, ZcrxRequest},
    os::{LibcOs, process},
};
use worldports::{Clock, HandBackError, Mapping, ZcrxBuf, ZcrxConfig, ZcrxQueue};

/// The most refill entries the kernel takes (`IO_RQ_MAX_ENTRIES`).
const MAX_REFILL: u32 = 32_768;
/// The size of a refill entry, `struct io_uring_zcrx_rqe`.
const RQE_SIZE: usize = 16;
/// The bits of a completion's offset that name the area (`IORING_ZCRX_AREA_MASK`).
pub(super) const AREA_MASK: u64 = !((1 << 48) - 1);

/// One registered queue: its id, its area, and its refill ring.
#[derive(Debug)]
pub(super) struct ZcrxRing {
    id: u32,
    /// The area's first byte and length, when it is host memory; `None` for a dma-buf.
    area: Option<(NonNull<u8>, usize)>,
    refill: Refill,
}

/// A queue's refill ring: the entries the program fills and the kernel reads, its head (the
/// kernel's) and its tail (the program's), over memory the ring maps.
#[derive(Debug)]
pub(super) struct Refill {
    head: NonNull<AtomicU32>,
    tail: NonNull<AtomicU32>,
    rqes: NonNull<u8>,
    entries: u32,
    area_token: u64,
    /// The next entry the ring fills, published by the tail.
    next: u32,
}

impl Refill {
    /// Returns the refill ring at `base`: its head and tail words at offsets `head` and `tail`,
    /// its `entries` (a power of two) entries from offset `rqes`, each naming an offset of the area
    /// tagged `area_token`.
    ///
    /// # Safety
    ///
    /// The two words are 4-aligned and the entries 8-aligned, all inside one mapping that stays
    /// mapped while the `Refill` lives; `entries` is a power of two, not zero; only the kernel
    /// stores the head and only this `Refill` the tail and the entries.
    pub(super) unsafe fn new(base: NonNull<u8>, head: u32, tail: u32, rqes: u32, entries: u32, area_token: u64) -> Self {
        // SAFETY: each offset lies inside the mapping (the caller's contract), so not null.
        let at = |offset: u32| unsafe { base.add(offset as usize) };
        Self {
            head: at(head).cast(),
            tail: at(tail).cast(),
            rqes: at(rqes),
            entries,
            area_token,
            next: 0,
        }
    }

    /// Publishes `len` bytes at `offset` of the area: `false` when the ring is full.
    #[expect(clippy::cast_ptr_alignment, reason = "the entries start 8-aligned (the constructor's contract) and each is 16 bytes")]
    pub(super) fn push(&mut self, offset: u64, len: u32) -> bool {
        // SAFETY: the head is a word of the mapping (the constructor's contract); the kernel
        // stores it, so it is read atomically.
        let head = unsafe { self.head.as_ref() }.load(Ordering::Acquire);
        if self.next.wrapping_sub(head) >= self.entries {
            return false;
        }
        let at = (self.next & (self.entries - 1)) as usize;
        let entry = self.rqes.as_ptr().wrapping_add(at * RQE_SIZE);
        // SAFETY: entry `at` is inside the entries (masked by their count), 8-aligned; the kernel
        // reads it only after the tail below passes it, and the check above keeps the ring from
        // passing the kernel's head.
        unsafe { ptr::write(entry.cast::<u64>(), offset | self.area_token) };
        // SAFETY: the same entry's `len`, 4-aligned at 8; its last 4 bytes are padding.
        unsafe { ptr::write(entry.wrapping_add(8).cast::<[u32; 2]>(), [len, 0]) };
        self.next = self.next.wrapping_add(1);
        // SAFETY: the tail word of the mapping, which only this `Refill` stores.
        unsafe { self.tail.as_ref() }.store(self.next, Ordering::Release);
        true
    }
}

/// The `len` bytes at `offset` of `area`, when it is host memory.
///
/// # Safety
///
/// `area`, when there is one, is mapped for its length for `'a`, and the bytes are lent to the
/// program (a receive answered them and no refill has given them back), so the card does not
/// write them while the borrow lives.
pub(super) unsafe fn area_slice<'a>(area: Option<(NonNull<u8>, usize)>, offset: u64, len: u32) -> io::Result<&'a [u8]> {
    let (addr, area_len) = area.ok_or_else(|| invalid("a dma-buf area has no host view"))?;
    let at = usize::try_from(offset).map_err(|_| invalid("a buffer past its area"))?;
    if at.checked_add(len as usize).is_none_or(|end| end > area_len) {
        return Err(invalid("a buffer past its area"));
    }
    // SAFETY: `len` bytes at `at` lie inside the area (checked above), which is mapped for `'a`;
    // the card does not write them while they are lent (this function's contract).
    Ok(unsafe { core::slice::from_raw_parts(addr.as_ptr().wrapping_add(at), len as usize) })
}

/// An `InvalidInput` the ring answers itself.
#[cold]
fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

impl<K: Kernel> RingCore<K> {
    /// Returns the index of the queue registered as `queue`.
    pub(super) fn zcrx_index(&self, queue: &ZcrxQueue) -> io::Result<usize> {
        let id = self.identity.read_zcrx_queue(queue)?;
        self.zcrx.iter().position(|z| z.id == id).ok_or_else(|| invalid("no zero-copy receive queue of this ring has that id"))
    }

    /// Publishes `len` bytes at `offset` of queue `q`'s area to its refill ring: `false` when the
    /// refill ring is full.
    pub(super) fn zcrx_push(&mut self, q: usize, offset: u64, len: u32) -> bool {
        self.zcrx.get_mut(q).is_some_and(|z| z.refill.push(offset, len))
    }

    /// Returns the `len` bytes at `offset` of queue `q`'s area, when it is host memory.
    ///
    /// # Safety
    ///
    /// The bytes are lent to the program (a receive answered them and no refill has given them
    /// back), so the card does not write them while the borrow lives.
    pub(super) unsafe fn zcrx_slice(&self, q: usize, offset: u64, len: u32) -> io::Result<&[u8]> {
        let z = self.zcrx.get(q).ok_or_else(|| invalid("no zero-copy receive queue of this ring has that index"))?;
        // SAFETY: an anonymous area stays mapped, never unmapped or remapped, until the ring is
        // dropped (`ring_zcrx_register`'s `# Safety`), and the borrow is the ring's; `area_slice`
        // refuses a dma-buf area, which has no address; the bytes are lent (this function's
        // contract).
        unsafe { area_slice(z.area, offset, len) }
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// `ring_zcrx_register` and its dma-buf form: maps a refill ring, registers the queue with
    /// `area`, and books both.
    ///
    /// # Safety
    ///
    /// The calls' contract: an anonymous area stays mapped, and is never remapped, until the ring
    /// is dropped; no reference points into it but through the ring until the kernel has
    /// restarted the queue after the drop.
    pub(in crate::os) unsafe fn zcrx_registered(&self, ring: &mut RingCore<K>, cfg: &ZcrxConfig, area: ZcrxAreaRequest) -> io::Result<ZcrxQueue> {
        ring.live()?;
        // A completion books its queue's index in a `u16`, so a ring holds fewer queues than that.
        if ring.zcrx.len() >= usize::from(u16::MAX) {
            return Err(invalid("a ring holds fewer than 65,535 zero-copy receive queues"));
        }
        if cfg.refill_entries == 0 || cfg.refill_entries > MAX_REFILL {
            return Err(invalid("a refill ring holds 1 to 32,768 entries"));
        }
        if let ZcrxAreaRequest::Memory { addr, len } = area {
            let page = page_size();
            if len == 0 || !len.is_multiple_of(page) || !addr.as_ptr().addr().is_multiple_of(page) {
                return Err(invalid("a zero-copy receive area is whole pages"));
            }
        }
        let entries = cfg.refill_entries.next_power_of_two();
        let refill_len = pages(page_size() + entries as usize * RQE_SIZE)?.get();
        let map = self.private_map(refill_len)?;
        let refill = NonNull::new(map.as_ptr()).unwrap_or_else(|| unreachable!("a mapping is never at 0"));
        let req = ZcrxRequest {
            ifindex: cfg.ifindex,
            rxq: cfg.rxq,
            entries,
            area,
            refill,
            refill_len,
        };
        // SAFETY: the refill ring is the ring's own mapping, kept by `regions` until after the
        // ring's descriptor closes; the area's promise is the caller's (this function's contract).
        let got = unsafe { self.kernel.io_uring_register_zcrx(ring.regions.fd.as_fd(), req) }?;
        let words_fit = |at: u32| at.is_multiple_of(4) && at as usize + 4 <= refill_len;
        let entries_fit = got.entries.is_power_of_two()
            && got.rqes.is_multiple_of(8)
            && (got.entries as usize)
                .checked_mul(RQE_SIZE)
                .and_then(|n| n.checked_add(got.rqes as usize))
                .is_some_and(|end| end <= refill_len);
        // The kernel holds the queue and its refill pages from here: the mapping lives as long
        // as the ring, whether or not the ring can use the queue.
        ring.regions.zcrx_rings.push(map);
        if !words_fit(got.head) || !words_fit(got.tail) || !entries_fit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the kernel's refill ring does not fit its memory: the queue stays the ring's, unused, until the ring is dropped",
            ));
        }
        ring.zcrx.push(ZcrxRing {
            id: got.id,
            area: match area {
                ZcrxAreaRequest::Memory { addr, len } => Some((addr, len)),
                ZcrxAreaRequest::DmaBuf { .. } => None,
            },
            // SAFETY: the offsets fit the mapping and are aligned (checked above); the mapping is
            // kept in `regions` past the ring's descriptor; the kernel stores only the head.
            refill: unsafe { Refill::new(refill, got.head, got.tail, got.rqes, got.entries, got.area_token) },
        });
        Ok(ring.identity.zcrx_queue(got.id))
    }

    /// `ring_zcrx_bytes`: a lent buffer's bytes.
    pub(in crate::os) fn zcrx_bytes<'r>(ring: &'r RingCore<K>, buf: &'r ZcrxBuf) -> io::Result<&'r [u8]> {
        ring.live()?;
        let (q, offset, len) = ring.identity.read_zcrx_buf(buf)?;
        // SAFETY: `buf` is this ring's (read above), minted once for a piece a receive lent and
        // consumed by the refill that gives it back, which needs it by value: while it is
        // borrowed here the piece is lent, and the card does not write it.
        unsafe { ring.zcrx_slice(q as usize, offset, len) }
    }

    /// `ring_zcrx_refill`: gives a lent buffer back to its queue.
    pub(in crate::os) fn zcrx_refilled(ring: &mut RingCore<K>, buf: ZcrxBuf) -> Result<(), HandBackError<ZcrxBuf>> {
        let checked = ring.live().and_then(|()| ring.identity.read_zcrx_buf(&buf));
        let (q, offset, len) = match checked {
            Ok(parts) => parts,
            Err(error) => return Err(HandBackError { error, value: buf }),
        };
        if ring.zcrx_push(q as usize, offset, len) {
            Ok(())
        } else {
            Err(HandBackError {
                error: io::Error::new(io::ErrorKind::WouldBlock, "the refill ring is full"),
                value: buf,
            })
        }
    }
}

/// The page size, in bytes.
fn page_size() -> usize {
    process::page_size().get()
}

#[cfg(test)]
mod tests {
    use core::{ptr::NonNull, sync::atomic::Ordering};

    use super::{Refill, area_slice};

    /// A refill ring of `N` entries in words of its own: head at 0, tail at 4, entries from 64.
    struct Words<const N: usize>(Box<[u64]>);

    impl<const N: usize> Words<N> {
        fn new() -> Self {
            Self(vec![0u64; 8 + 2 * N].into_boxed_slice())
        }
        fn refill(&mut self, token: u64) -> Refill {
            let base = NonNull::new(self.0.as_mut_ptr().cast::<u8>()).expect("a box is never at 0");
            let n = u32::try_from(N).expect("small");
            // SAFETY: the words are 8-aligned, live as long as the test's `Refill`, and the test
            // stores the head as the kernel would.
            unsafe { Refill::new(base, 0, 4, 64, n, token) }
        }
        /// Entry `i`: its offset word and its `len` and padding.
        fn entry(&self, i: usize) -> (u64, u64) {
            (self.0[8 + 2 * i], self.0[8 + 2 * i + 1])
        }
    }

    #[test]
    fn a_refill_fills_to_full_and_moves_on_as_the_kernel_reads() {
        let mut w = Words::<4>::new();
        let mut r = w.refill(1 << 48);
        for i in 0..4 {
            assert!(r.push(i * 4096, 100), "entry {i}");
        }
        assert!(!r.push(0, 1), "a fifth with the kernel's head at 0");
        // SAFETY: the test's own head word, stored as the kernel stores it.
        unsafe { r.head.as_ref() }.store(1, Ordering::Release);
        assert!(r.push(5 * 4096, 7), "the kernel read one");
        // SAFETY: as above, the test's own tail word.
        assert_eq!(unsafe { r.tail.as_ref() }.load(Ordering::Acquire), 5);
        // The fifth went to entry 0 again, over the one the kernel read.
        let len_pad = |len: u32| u64::from_ne_bytes([len.to_ne_bytes(), [0; 4]].concat().try_into().expect("8 bytes"));
        assert_eq!(w.entry(0), ((1 << 48) | (5 * 4096), len_pad(7)));
        assert_eq!(w.entry(1), ((1 << 48) | 4096, len_pad(100)));
        assert_eq!(w.entry(3), ((1 << 48) | (3 * 4096), len_pad(100)));
    }

    #[test]
    fn a_refill_wraps_its_counter_past_u32_max() {
        let mut w = Words::<2>::new();
        let mut r = w.refill(0);
        r.next = u32::MAX;
        // SAFETY: the test's own head word.
        unsafe { r.head.as_ref() }.store(u32::MAX, Ordering::Release);
        assert!(r.push(8, 1));
        assert!(r.push(16, 2));
        assert!(!r.push(24, 3), "two out, two entries");
        assert_eq!(r.next, 1);
        assert_eq!((w.entry(1).0, w.entry(0).0), (8, 16), "u32::MAX is entry 1, 0 is entry 0");
    }

    #[test]
    fn an_area_slice_stays_inside_its_area() {
        let area = [7u8; 64];
        let at = Some((NonNull::new(area.as_ptr().cast_mut()).expect("a vector is never at 0"), area.len()));
        // SAFETY: the vector is the area, alive for the test, and no one writes it.
        assert_eq!(unsafe { area_slice(at, 60, 4) }.expect("inside"), &[7; 4]);
        // SAFETY: as above.
        assert!(unsafe { area_slice(at, 61, 4) }.is_err());
        // SAFETY: as above.
        assert!(unsafe { area_slice(at, u64::MAX, 1) }.is_err());
        // SAFETY: no area at all.
        assert!(unsafe { area_slice(None, 0, 1) }.is_err());
    }
}
