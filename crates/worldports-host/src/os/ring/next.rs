//! The ring's completions lent to the program: [`LibcCompletion`], and `ring_next`, which reads
//! past the ring's own completions to the next of the program's.

use core::{fmt, marker::PhantomData};
use std::{io, os::fd::AsFd};

use super::{
    RingCore,
    buffers::FixedOut,
    ledger::{Owner, Tag, Unregistered},
    reap::Reaped,
    sqe::CQE_F_MORE,
    zcrx::AREA_MASK,
};
use crate::{
    Kernel,
    kernel::RawCall,
    linux::os as raw,
    os::{LibcOs, waits::readiness_of},
};
use worldports::{AnyThread, Clock, Completion, FixedFile, FixedSlice, ForkGuard, NvmeCompletion, Readiness, RecvMeta, RingIssuer, Slot, Token, ZcrxBuf};

/// One completion of a [`LibcRing`](super::LibcRing), lent by `os.ring_next`: it borrows the ring until dropped.
///
/// Its drop returns the slot it holds to a pool, unless the program took it
/// ([`Completion::take_slot`]), and unregisters an accepted socket's fixed file the program did
/// not take.
pub struct LibcCompletion<'r, K: Kernel, I: RingIssuer = AnyThread> {
    /// The ring's issuer, which keeps a single-issuer ring's completion on its thread.
    issuer: PhantomData<I>,
    ring: &'r mut RingCore<K>,
    token: Token,
    res: i32,
    flags: u32,
    tag: Tag,
    /// The slot the completion holds, done, until taken or dropped.
    slot: Option<u32>,
    /// The entry an accept filled, and its generation, until taken or dropped.
    accepted: Option<(u32, u32)>,
    extra: u64,
    /// A fixed read's or write's slice, until taken.
    fixed: Option<FixedOut>,
    /// A zero-copy receive's piece (its queue's index, offset and length), until taken.
    zcrx: Option<(u32, u64, u32)>,
}

impl<K: Kernel, I: RingIssuer> fmt::Debug for LibcCompletion<'_, K, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcCompletion")
            .field("token", &self.token)
            .field("res", &self.res)
            .field("flags", &self.flags)
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

impl<K: Kernel, I: RingIssuer> Completion<I> for LibcCompletion<'_, K, I> {
    #[inline]
    fn token(&self) -> Token {
        self.token
    }

    #[inline]
    fn result(&self) -> io::Result<usize> {
        match usize::try_from(self.res) {
            Ok(n) => Ok(n),
            Err(_) if self.tag == Tag::Timeout && self.res == -libc::ETIME => Err(io::Error::from(io::ErrorKind::TimedOut)),
            Err(_) => Err(io::Error::from_raw_os_error(-self.res)),
        }
    }

    #[inline]
    fn bytes(&self) -> &[u8] {
        match (self.tag, self.slot, usize::try_from(self.res)) {
            (Tag::NvmeRead, Some(i), Ok(0)) => {
                let len = self.ring.ledger.len(i) as usize;
                // SAFETY: as below; the command moved the slot's length, at most the slot.
                unsafe { self.ring.slot_ref(i, len) }
            }
            (Tag::RecvZc, _, _) => match self.zcrx {
                // SAFETY: the piece is lent to this completion, which borrows the ring: no refill
                // gives it back while the bytes are borrowed, so the card does not write them.
                Some((q, offset, len)) => unsafe { self.ring.zcrx_slice(q as usize, offset, len) }.unwrap_or(&[]),
                None => &[],
            },
            (Tag::Recv | Tag::RecvMsg | Tag::Read, Some(i), Ok(n)) => {
                let len = n.min(self.ring.slot_len as usize);
                // SAFETY: slot `i` is done, lent to this completion (the books' one place per
                // slot): no operation names it and no pool holds it, and the completion borrows
                // the ring, so nothing hands it to the kernel while the bytes are borrowed.
                unsafe { self.ring.slot_ref(i, len) }
            }
            _ => &[],
        }
    }

    #[inline]
    fn meta(&self) -> Option<&RecvMeta> {
        // The ring's `received` is this completion's: it was read at its reap, and the
        // completion borrows the ring, so no other reap writes it while the borrow lives.
        (self.tag == Tag::RecvMsg && self.res >= 0).then_some(&self.ring.received)
    }

    #[inline]
    fn readiness(&self) -> Option<Readiness> {
        let mask = i16::try_from(self.res).ok().filter(|_| self.tag == Tag::Poll && self.res >= 0)?;
        Some(readiness_of(mask))
    }

    #[inline]
    fn nvme(&self) -> Option<NvmeCompletion> {
        matches!(self.tag, Tag::Nvme | Tag::NvmeRead).then(|| NvmeCompletion {
            status: u16::try_from(self.res).unwrap_or(u16::MAX),
            result: self.extra,
        })
    }

    #[inline]
    fn more(&self) -> bool {
        self.flags & CQE_F_MORE != 0
    }

    #[inline]
    fn no_buffers(&self) -> bool {
        matches!(self.tag, Tag::Recv | Tag::RecvMsg) && self.res == -libc::ENOBUFS
    }

    fn take_slot(&mut self) -> Option<Slot<I>> {
        let i = self.slot.take()?;
        let generation = self.ring.ledger.take(i);
        Some(self.ring.identity.slot(i, generation))
    }

    fn take_fixed_file(&mut self) -> Option<FixedFile<I>> {
        let (i, generation) = self.accepted.take()?;
        Some(self.ring.identity.fixed_file(i, generation, None))
    }

    fn take_zcrx(&mut self) -> Option<ZcrxBuf> {
        let (q, offset, len) = self.zcrx.take()?;
        Some(self.ring.identity.zcrx_buf(q, offset, len))
    }

    #[inline]
    fn take_fixed_slice(&mut self) -> Option<FixedSlice> {
        let f = self.fixed.take()?;
        Some(self.ring.identity.fixed_slice(f.index, f.generation, f.offset, f.len, f.offset_align))
    }
}

impl<K: Kernel, I: RingIssuer> Drop for LibcCompletion<'_, K, I> {
    fn drop(&mut self) {
        if self.ring.guard.is_forked() {
            return;
        }
        if let Some(i) = self.slot.take() {
            let to = self.ring.ledger.release(i);
            self.ring.home(i, to);
        }
        if let Some((i, generation)) = self.accepted.take()
            && self.ring.ledger.unregister(i, generation) == Ok(Unregistered::EmptyNow)
        {
            self.ring.entry_empty(i);
        }
        // A piece not taken goes back to its queue; with the refill ring full it is lost to the
        // queue, which then has one buffer fewer.
        if let Some((q, offset, len)) = self.zcrx.take() {
            let _ = self.ring.zcrx_push(q as usize, offset, len);
        }
    }
}

impl<K: Kernel> RingCore<K> {
    /// Returns `len` bytes of slot `i`.
    ///
    /// # Safety
    ///
    /// As [`RingCore::slot_mut`]: slot `i` is lent or done, and `len` is at most the slot's
    /// length.
    #[inline]
    unsafe fn slot_ref(&self, i: u32, len: usize) -> &[u8] {
        let at = self.slot_at[i as usize];
        // SAFETY: `len` bytes at `at` are inside one slot of a mapping `regions` keeps mapped
        // while the ring lives; the kernel does not write them (this function's contract).
        unsafe { core::slice::from_raw_parts(at.as_ptr(), len) }
    }

    /// Moves completions the kernel kept for want of room into the queue; on a single-issuer ring
    /// runs the completion work the kernel deferred to its issuer, and on a polled ring with
    /// something in flight looks at the device: an enter that waits for none. A kernel that
    /// refuses the wait leaves them, to be moved at the next enter.
    fn flush_overflow(&self, admitted: bool) {
        if admitted && (self.cq_overflowed() || self.issuer.is_some() || (self.polls_itself() && self.ledger.in_flight() > 0)) {
            let _ = raw::io_uring_enter(self.as_fd(), 0, 0, None, raw::SqThread::woken(self.sq_asleep()));
        }
    }

    /// Reads past the ring's own completions to the next of the program's, settled in the books.
    fn next_reaped(&mut self, admitted: bool) -> Option<Reaped> {
        self.pay_owed_cancels();
        loop {
            let r = self.reap().or_else(|| {
                self.flush_overflow(admitted);
                self.reap()
            })?;
            if r.book.is_some_and(|op| matches!(op.owner, Owner::Program(_))) {
                return Some(r);
            }
        }
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// `ring_next`: the next of the program's completions, lent.
    pub(in crate::os) fn ring_reaped<'r, I: RingIssuer>(&self, ring: &'r mut RingCore<K>) -> io::Result<Option<LibcCompletion<'r, K, I>>> {
        ring.live()?;
        let admitted = self.kernel.admits_real(RawCall::IoUringEnter);
        let Some(r) = ring.next_reaped(admitted) else {
            return Ok(None);
        };
        let Some(op) = r.book else { unreachable!("`next_reaped` answers only the program's") };
        let Owner::Program(token) = op.owner else {
            unreachable!("`next_reaped` answers only the program's")
        };
        let slot = r.picked.or_else(|| op.slot.filter(|_| r.last));
        if op.tag == Tag::Read
            && let Some(i) = slot
        {
            let _ = ring.ledger.set_len(i, usize::try_from(r.res).unwrap_or(0), ring.slot_len);
        }
        let accepted = if op.tag == Tag::Accept {
            let accepted = u32::try_from(r.res).ok().and_then(|i| ring.ledger.accepted(i).map(|generation| (i, generation)));
            // An accepted socket is of its listener's family.
            if let (Some((i, _)), Some(listener)) = (accepted, op.file) {
                let family = ring.ledger.family(listener);
                ring.ledger.set_family(i, family);
            }
            accepted
        } else {
            None
        };
        // A zero-copy receive's piece: its offset in the area is in the completion's second half,
        // past the area's id.
        let zcrx = (op.tag == Tag::RecvZc)
            .then(|| u32::try_from(r.res).ok().filter(|&len| len > 0))
            .flatten()
            .map(|len| (u32::from(op.group.unwrap_or(u16::MAX)), r.extra & !AREA_MASK, len));
        Ok(Some(LibcCompletion {
            issuer: PhantomData,
            ring,
            token: Token(token),
            res: r.res,
            flags: r.flags,
            tag: op.tag,
            slot,
            accepted,
            extra: r.extra,
            fixed: r.fixed,
            zcrx,
        }))
    }
}
