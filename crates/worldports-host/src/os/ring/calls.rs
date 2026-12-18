//! The ring's calls on its table and its slots, and its submit: each checks the ring's fork
//! guard, then the claim's ring and generation, before it changes anything.

use core::{ffi::c_int, ptr::NonNull};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    vec::Vec,
};

use super::{
    RingCore,
    buffers::Buffers,
    ledger::{Refusal, Unregistered},
    prep::stale_buffer,
};
use crate::{
    Kernel, RingMemory, RingRegister,
    kernel::RawCall,
    linux::{net::SO_DOMAIN, os as raw},
    os::LibcOs,
};
use worldports::{
    AsDescriptor, BufferIndex, BufferRelease, Clock, Cns, FixedFile, Group, HandBackError, IdentifyPage, IpFamily, NvmeNamespace, PolledRefusal, RingIdentity, RingIssuer, RingStats, Slot, StatxMask,
    makedev,
};

/// `S_IFMT`, `S_IFCHR` and `S_IFSOCK`: a file's type bits, a character device's and a socket's.
const S_IFMT: u16 = 0o170_000;
const S_IFCHR: u16 = 0o020_000;
const S_IFSOCK: u16 = 0o140_000;
/// The longest range one registered-buffer entry takes: the kernel's limit, 1 GiB.
const MAX_BUFFER: u32 = 1 << 30;

/// The `InvalidInput` of a refused claim.
#[cold]
#[inline(never)]
pub(super) fn refused(why: Refusal) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

impl<K: Kernel> RingCore<K> {
    /// Returns `slot`'s index once it is checked: this ring's, lent at its generation.
    #[inline]
    pub(super) fn lent<I: RingIssuer>(&self, slot: &Slot<I>) -> io::Result<u32> {
        let (i, generation) = self.identity.read_slot(slot)?;
        self.ledger.check_lent(i, generation).map_err(refused)?;
        Ok(i)
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// Submits every entry pushed and not yet taken, and runs the completions due to this thread,
    /// never waiting: how many the kernel took. A ring with a submission thread, which takes each
    /// entry itself, is entered only to wake it, and answers the entries it had not yet taken.
    pub(in crate::os) fn ring_submitted(&self, ring: &mut RingCore<K>) -> io::Result<u32> {
        ring.live()?;
        self.admit_wait(RawCall::IoUringEnter)?;
        ring.pay_owed_cancels();
        let pending = ring.sq_pending();
        let asleep = ring.sq_asleep();
        if ring.sq_poll && !asleep {
            return Ok(pending);
        }
        raw::io_uring_enter(ring.as_fd(), pending, 0, None, raw::SqThread::woken(asleep))
    }

    /// Submits for a push the queue had no room for: on a ring with a submission thread, returns
    /// once the thread has freed an entry.
    pub(super) fn ring_made_room(&self, ring: &mut RingCore<K>) -> io::Result<u32> {
        if !ring.sq_poll {
            return self.ring_submitted(ring);
        }
        ring.live()?;
        self.admit_wait(RawCall::IoUringEnter)?;
        raw::io_uring_enter(ring.as_fd(), ring.sq_pending(), 0, None, raw::SqThread::MakeRoom)
    }

    /// `ring_register`.
    pub(in crate::os) fn ring_registered<I: RingIssuer>(&self, ring: &mut RingCore<K>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile<I>> {
        ring.live()?;
        let fd = fd.as_descriptor().fd()?;
        let i = ring.ledger.vacant_entry().ok_or_else(|| io::Error::from_raw_os_error(libc::ENFILE))?;
        let st = self.kernel.statx(fd, StatxMask::MODE)?;
        let rdev = (st.mode & S_IFMT == S_IFCHR).then(|| makedev(st.rdev.0, st.rdev.1));
        if ring.io_poll && !self.polls(&st) {
            return Err(PolledRefusal::NoPollQueues.into());
        }
        // A character device that answers an NVMe namespace id is a namespace device: the id is
        // what the ring writes into an `nvme_raw` command. Any other answers `ENOTTY`, with no
        // `ioctl` sent to a device whose major is not NVMe's.
        let nsid = if rdev.is_some() { self.kernel.nvme_ns_id(fd).ok() } else { None };
        // A socket's family picks the IPv4 or IPv6 form of a message send's control messages,
        // which the push, making no system call, cannot ask the socket for.
        let family = if st.mode & S_IFMT == S_IFSOCK { self.ip_family(fd) } else { None };
        self.kernel.io_uring_register(ring.as_fd(), RingRegister::File { at: i, fd: Some(fd) })?;
        let generation = ring.ledger.opened(i, rdev);
        if let Some(nsid) = nsid {
            ring.ledger.set_nsid(i, nsid);
        }
        ring.ledger.set_family(i, family);
        Ok(ring.identity.fixed_file(i, generation, rdev))
    }

    /// The IP family of socket `fd` (`SO_DOMAIN`), `None` for another family or a refused read.
    fn ip_family(&self, fd: BorrowedFd<'_>) -> Option<IpFamily> {
        let mut domain = [0u8; size_of::<c_int>()];
        let n = self.kernel.getsockopt(fd, libc::SOL_SOCKET, SO_DOMAIN, &mut domain).ok()?;
        match (n == domain.len()).then(|| c_int::from_ne_bytes(domain))? {
            libc::AF_INET => Some(IpFamily::V4),
            libc::AF_INET6 => Some(IpFamily::V6),
            _ => None,
        }
    }

    /// `ring_unregister`: empties the entry now if nothing names it, or marks it closing and
    /// pushes and submits the ring's cancel of it (owed, and pushed at the next completion, when
    /// the queue is full). A refused submit leaves the cancel pushed for the next.
    pub(in crate::os) fn ring_unregistered<I: RingIssuer>(&self, ring: &mut RingCore<K>, file: FixedFile<I>) -> Result<(), HandBackError<FixedFile<I>>> {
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
            // A polled ring runs no cancel: the entry empties when its operations end, as a
            // drive's do by themselves.
            Unregistered::Cancel if ring.io_poll => {}
            Unregistered::Cancel => {
                if !ring.push_recancel(i) {
                    ring.ledger.owe_cancel(i, true);
                }
                let _ = self.ring_submitted(ring);
            }
        }
        Ok(())
    }

    /// `ring_register_buffer`: registers `len` bytes at `addr` in the first empty caller entry.
    ///
    /// # Safety
    ///
    /// As [`Os::ring_register_buffer`](worldports::Os::ring_register_buffer).
    pub(in crate::os) unsafe fn ring_buffer_registered(&self, ring: &mut RingCore<K>, addr: NonNull<u8>, len: usize) -> io::Result<BufferIndex> {
        ring.live()?;
        let Ok(step @ 1..=MAX_BUFFER) = u32::try_from(len) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a registered range is 1 byte to 1 GiB"));
        };
        let i = ring.buffers.vacant().ok_or_else(|| io::Error::from_raw_os_error(libc::ENFILE))?;
        let tag = Buffers::tag(i, ring.buffers.next_generation(i));
        // SAFETY: the range is the caller's to hand the kernel until the claim is given back,
        // and while an operation may use it (this fn's contract, which `ring_buffer_unregistered`
        // keeps by refusing while one is out); entry `i` is empty and unpinned, so nothing else
        // is replaced.
        unsafe { self.kernel.io_uring_register_memory(ring.as_fd(), RingMemory::TaggedBuffer { at: i, addr, len: step, tag }) }?;
        let generation = ring.buffers.registered(i, addr.addr().get(), len);
        Ok(ring.identity.buffer(i, generation, addr.addr().get(), len))
    }

    /// `ring_unregister_buffer`: empties the entry once no fixed operation naming it is out.
    pub(in crate::os) fn ring_buffer_unregistered(&self, ring: &mut RingCore<K>, buffer: BufferIndex) -> Result<BufferRelease, HandBackError<BufferIndex>> {
        if let Err(error) = ring.live() {
            return Err(HandBackError { error, value: buffer });
        }
        let checked = ring
            .identity
            .read_buffer(&buffer)
            .and_then(|(i, generation)| ring.buffers.may_empty(i, generation).map(|()| i).map_err(stale_buffer));
        let i = match checked {
            Ok(i) => i,
            Err(error) => return Err(HandBackError { error, value: buffer }),
        };
        if let Err(error) = self.kernel.io_uring_register(ring.as_fd(), RingRegister::EmptyBuffer { at: i }) {
            return Err(HandBackError { error, value: buffer });
        }
        ring.buffers.emptied(i);
        let (index, generation) = ring.identity.retire_buffer(buffer);
        Ok(ring.identity.release(index, generation))
    }

    /// `ring_buffer_released`.
    pub(in crate::os) fn ring_release_read(ring: &RingCore<K>, release: BufferRelease) -> io::Result<bool> {
        ring.live()?;
        let (index, generation) = ring.identity.read_release(&release)?;
        Ok(ring.buffers.released(index, generation))
    }

    /// `ring_released_buffers`.
    pub(in crate::os) fn ring_releases_drained(ring: &mut RingCore<K>, out: &mut Vec<BufferRelease>) -> io::Result<usize> {
        ring.live()?;
        let before = out.len();
        let identity = &ring.identity;
        ring.buffers.drain_released(|index, generation| out.push(identity.release(index, generation)));
        Ok(out.len() - before)
    }

    /// `ring_recv_group`.
    pub(in crate::os) fn ring_group(ring: &RingCore<K>) -> io::Result<Group> {
        ring.live()?;
        Ok(ring.identity.group(0))
    }

    /// `ring_take_slot`.
    pub(in crate::os) fn ring_lent<I: RingIssuer>(ring: &mut RingCore<K>) -> io::Result<Option<Slot<I>>> {
        ring.live()?;
        Ok(ring.ledger.lend().map(|(i, generation)| ring.identity.slot(i, generation)))
    }

    /// `ring_fill_at` (and `ring_fill`, at 0 and setting the length): the bytes copied.
    pub(in crate::os) fn ring_filled<I: RingIssuer>(ring: &mut RingCore<K>, slot: &Slot<I>, at: usize, bytes: &[u8], extend: bool) -> io::Result<usize> {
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
    pub(in crate::os) fn ring_len_set<I: RingIssuer>(ring: &mut RingCore<K>, slot: &Slot<I>, len: usize) -> io::Result<()> {
        ring.live()?;
        let i = ring.lent(slot)?;
        ring.ledger.set_len(i, len, ring.slot_len).map_err(refused)
    }

    /// `ring_slot_bytes_mut`.
    pub(in crate::os) fn ring_bytes<'r, I: RingIssuer>(ring: &'r mut RingCore<K>, slot: &Slot<I>) -> io::Result<&'r mut [u8]> {
        ring.live()?;
        let i = ring.lent(slot)?;
        // SAFETY: as in `ring_filled`; the slice borrows the ring, so no call can push the slot
        // while it lives.
        Ok(unsafe { ring.slot_mut(i) })
    }

    /// `ring_give_back`.
    pub(in crate::os) fn ring_given_back<I: RingIssuer>(ring: &mut RingCore<K>, slot: Slot<I>) -> Result<(), HandBackError<Slot<I>>> {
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
    pub(in crate::os) fn ring_counted(ring: &RingCore<K>) -> io::Result<RingStats> {
        ring.live()?;
        let (lent, closing, stuck_entries) = ring.ledger.counts();
        Ok(RingStats {
            in_flight: ring.ledger.in_flight(),
            lent,
            closing,
            stuck_entries,
            lost_slots: RingIdentity::lost_slots(),
            lost_fixed_files: RingIdentity::lost_fixed_files(),
            buffers: ring.buffers.registered_count(),
            fixed_in_flight: ring.buffers.in_flight(),
            unpinning: ring.buffers.unpinning(),
            lost_buffers: RingIdentity::lost_buffers(),
        })
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// The device number of `fd`, a character device; `InvalidInput` for any other descriptor.
    fn char_device(&self, fd: BorrowedFd<'_>) -> io::Result<u64> {
        let st = self.kernel.statx(fd, StatxMask::MODE)?;
        if st.mode & S_IFMT != S_IFCHR {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a character device: an NVMe namespace is read from its `/dev/ngXnY`"));
        }
        Ok(makedev(st.rdev.0, st.rdev.1))
    }

    /// `nvme_identify`: the page `cns` names, through the namespace device `fd`.
    pub(in crate::os) fn nvme_identified(&self, fd: BorrowedFd<'_>, cns: Cns) -> io::Result<IdentifyPage> {
        self.char_device(fd)?;
        let nsid = match cns {
            Cns::Namespace => self.kernel.nvme_ns_id(fd)?,
            _ => 0,
        };
        self.kernel.nvme_identify(fd, nsid, cns)
    }

    /// `nvme_namespace`: the namespace of the character device `fd`, read from its Identify
    /// Namespace page.
    pub(in crate::os) fn nvme_namespace_of(&self, fd: BorrowedFd<'_>) -> io::Result<NvmeNamespace> {
        let rdev = self.char_device(fd)?;
        let nsid = self.kernel.nvme_ns_id(fd)?;
        let page = self.kernel.nvme_identify(fd, nsid, Cns::Namespace)?;
        let (lba_size, metadata_size, extended_lba) = lba_format(page.as_bytes())?;
        // SAFETY: every value is the device's own, read from the device `rdev` names (the
        // `Kernel`'s *NVMe facts*).
        Ok(unsafe { NvmeNamespace::from_parts(rdev, nsid, lba_size, metadata_size, extended_lba) })
    }
}

/// The block size, metadata size and interleaving of the format an Identify Namespace page says
/// is in use: `FLBAS` (byte 26) picks one of the `LBAF` entries from byte 128, four bytes each
/// (`MS` u16, `LBADS` u8 as a power of two).
fn lba_format(page: &[u8; IdentifyPage::LEN]) -> io::Result<(u32, u16, bool)> {
    let flbas = page[26];
    let index = usize::from(flbas & 0x0F) | (usize::from((flbas >> 5) & 0x03) << 4);
    let at = 128 + 4 * index;
    let ms = u16::from_le_bytes([page[at], page[at + 1]]);
    let lbads = page[at + 2];
    // A block is at least 512 bytes (2^9); a page naming a smaller or absurd one is no format.
    if !(9..32).contains(&lbads) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the Identify page names no block size"));
    }
    Ok((1 << lbads, ms, flbas & 0x10 != 0))
}

#[cfg(test)]
mod tests {
    use super::lba_format;
    use worldports::IdentifyPage;

    /// An Identify Namespace page whose `FLBAS` is `flbas` and whose format `index` has
    /// metadata `ms` and blocks of 2^`lbads` bytes.
    fn page(flbas: u8, index: usize, ms: u16, lbads: u8) -> [u8; IdentifyPage::LEN] {
        let mut p = [0; IdentifyPage::LEN];
        p[26] = flbas;
        let at = 128 + 4 * index;
        p[at..at + 2].copy_from_slice(&ms.to_le_bytes());
        p[at + 2] = lbads;
        p
    }

    #[test]
    fn the_format_in_use_is_the_one_flbas_names() {
        assert_eq!(lba_format(&page(0x01, 1, 0, 12)).ok(), Some((4096, 0, false)));
        assert_eq!(lba_format(&page(0x00, 0, 0, 9)).ok(), Some((512, 0, false)));
        assert_eq!(lba_format(&page(0x12, 2, 8, 9)).ok(), Some((512, 8, true)), "bit 4: metadata interleaved");
        assert_eq!(lba_format(&page(0x23, 19, 0, 12)).ok(), Some((4096, 0, false)), "bits 5 and 6 are the index's high bits");
    }

    #[test]
    fn a_page_naming_no_block_size_is_refused() {
        assert!(lba_format(&page(0, 0, 0, 0)).is_err());
        assert!(lba_format(&page(0, 0, 0, 8)).is_err());
        assert!(lba_format(&page(0, 0, 0, 32)).is_err());
    }
}
