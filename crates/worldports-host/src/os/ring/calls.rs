//! The ring's calls on its table and its slots, and its submit: each checks the ring's fork
//! guard, then the claim's ring and generation, before it changes anything.

use std::{io, os::fd::AsFd};

use super::{
    LibcRing,
    ledger::{Refusal, Unregistered},
};
use crate::{Kernel, RingRegister, kernel::RawCall, linux::os as raw, os::LibcOs};
use worldports::{AsDescriptor, Clock, FixedFile, Group, HandBackError, RingIdentity, RingStats, Slot, StatxMask, makedev};

/// `S_IFMT` and `S_IFCHR`: a character device's type bits.
const S_IFMT: u16 = 0o170_000;
const S_IFCHR: u16 = 0o020_000;

/// The `InvalidInput` of a refused claim.
#[cold]
#[inline(never)]
fn refused(why: Refusal) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

impl<K: Kernel> LibcRing<K> {
    /// Returns `slot`'s index once it is checked: this ring's, lent at its generation.
    #[inline]
    fn lent(&self, slot: &Slot) -> io::Result<u32> {
        let (i, generation) = self.identity.read_slot(slot)?;
        self.ledger.check_lent(i, generation).map_err(refused)?;
        Ok(i)
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// Submits every entry pushed and not yet taken, and runs the completions due to this thread,
    /// never waiting: how many the kernel took.
    pub(in crate::os) fn ring_submitted(&self, ring: &mut LibcRing<K>) -> io::Result<u32> {
        ring.live()?;
        self.admit_wait(RawCall::IoUringEnter)?;
        raw::io_uring_enter(ring.as_fd(), ring.sq_pending(), 0, None)
    }

    /// `ring_register`.
    pub(in crate::os) fn ring_registered(&self, ring: &mut LibcRing<K>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile> {
        ring.live()?;
        let fd = fd.as_descriptor().fd()?;
        let i = ring.ledger.vacant_entry().ok_or_else(|| io::Error::from_raw_os_error(libc::ENFILE))?;
        let st = self.kernel.statx(fd, StatxMask::MODE)?;
        let rdev = (st.mode & S_IFMT == S_IFCHR).then(|| makedev(st.rdev.0, st.rdev.1));
        self.kernel.io_uring_register(ring.as_fd(), RingRegister::File { at: i, fd: Some(fd) })?;
        let generation = ring.ledger.opened(i, rdev);
        Ok(ring.identity.fixed_file(i, generation, rdev))
    }

    /// `ring_unregister`: empties the entry now if nothing names it, or marks it closing and
    /// pushes and submits the ring's cancel of it (owed, and pushed at the next completion, when
    /// the queue is full). A refused submit leaves the cancel pushed for the next.
    pub(in crate::os) fn ring_unregistered(&self, ring: &mut LibcRing<K>, file: FixedFile) -> Result<(), HandBackError<FixedFile>> {
        if let Err(error) = ring.live() {
            return Err(HandBackError { error, value: file });
        }
        let checked = ring
            .identity
            .read_fixed_file(&file)
            .and_then(|(i, generation, _)| ring.ledger.unregister(i, generation).map(|u| (i, u)).map_err(refused));
        let (i, unregistered) = match checked {
            Ok(done) => done,
            Err(error) => return Err(HandBackError { error, value: file }),
        };
        let _ = ring.identity.retire_fixed_file(file);
        match unregistered {
            Unregistered::EmptyNow => ring.entry_empty(i),
            Unregistered::Cancel => {
                if !ring.push_recancel(i) {
                    ring.ledger.owe_cancel(i, true);
                }
                let _ = self.ring_submitted(ring);
            }
        }
        Ok(())
    }

    /// `ring_recv_group`.
    pub(in crate::os) fn ring_group(ring: &LibcRing<K>) -> io::Result<Group> {
        ring.live()?;
        Ok(ring.identity.group(0))
    }

    /// `ring_take_slot`.
    pub(in crate::os) fn ring_lent(ring: &mut LibcRing<K>) -> io::Result<Option<Slot>> {
        ring.live()?;
        Ok(ring.ledger.lend().map(|(i, generation)| ring.identity.slot(i, generation)))
    }

    /// `ring_fill_at` (and `ring_fill`, at 0 and setting the length): the bytes copied.
    pub(in crate::os) fn ring_filled(ring: &mut LibcRing<K>, slot: &Slot, at: usize, bytes: &[u8], extend: bool) -> io::Result<usize> {
        ring.live()?;
        let i = ring.lent(slot)?;
        let slot_len = ring.slot_len;
        if at > slot_len as usize {
            return Err(refused(Refusal::PastEnd));
        }
        // SAFETY: slot `i` is lent at the claim's generation (checked above): no operation names
        // it and no pool holds it (the books' one place per slot).
        let dst = unsafe { ring.slot_mut(i) };
        let n = bytes.len().min(dst.len() - at);
        dst[at..at + n].copy_from_slice(&bytes[..n]);
        let end = at + n;
        let len = if extend { end.max(ring.ledger.len(i) as usize) } else { end };
        ring.ledger.set_len(i, len, slot_len).map_err(refused)?;
        Ok(n)
    }

    /// `ring_set_len`.
    pub(in crate::os) fn ring_len_set(ring: &mut LibcRing<K>, slot: &Slot, len: usize) -> io::Result<()> {
        ring.live()?;
        let i = ring.lent(slot)?;
        ring.ledger.set_len(i, len, ring.slot_len).map_err(refused)
    }

    /// `ring_slot_bytes_mut`.
    pub(in crate::os) fn ring_bytes<'r>(ring: &'r mut LibcRing<K>, slot: &Slot) -> io::Result<&'r mut [u8]> {
        ring.live()?;
        let i = ring.lent(slot)?;
        // SAFETY: as in `ring_filled`; the slice borrows the ring, so no call can push the slot
        // while it lives.
        Ok(unsafe { ring.slot_mut(i) })
    }

    /// `ring_give_back`.
    pub(in crate::os) fn ring_given_back(ring: &mut LibcRing<K>, slot: Slot) -> Result<(), HandBackError<Slot>> {
        if let Err(error) = ring.live() {
            return Err(HandBackError { error, value: slot });
        }
        let checked = ring
            .identity
            .read_slot(&slot)
            .and_then(|(i, generation)| ring.ledger.give_back(i, generation).map(|to| (i, to)).map_err(refused));
        match checked {
            Ok((i, to)) => {
                let _ = ring.identity.retire_slot(slot);
                ring.home(i, to);
                Ok(())
            }
            Err(error) => Err(HandBackError { error, value: slot }),
        }
    }

    /// `ring_stats`.
    pub(in crate::os) fn ring_counted(ring: &LibcRing<K>) -> io::Result<RingStats> {
        ring.live()?;
        let (lent, closing, stuck_entries) = ring.ledger.counts();
        Ok(RingStats {
            in_flight: ring.ledger.in_flight(),
            lent,
            closing,
            stuck_entries,
            lost_slots: RingIdentity::lost_slots(),
            lost_fixed_files: RingIdentity::lost_fixed_files(),
        })
    }
}
