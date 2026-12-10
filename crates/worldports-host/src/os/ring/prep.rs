//! A program's operation checked against the books and encoded as a submission entry, then
//! booked: every claim it carries checked before anything changes, so a refusal hands it back
//! whole.

use core::{ptr, ptr::NonNull, time::Duration};
use std::{io, net::SocketAddr};

use super::{
    LibcRing,
    calls::refused,
    ledger::{OpBook, Owner, Tag},
    sqe::{self, Sqe},
};
use crate::{
    Kernel,
    linux::{
        net::{MsgRoom, RawAddr},
        os as raw,
        os::NvmePassthru,
    },
    os::waits::events_of,
};
use worldports::{FixedFile, IpFamily, NvmeNamespace, OpKind, RingOp, SendMeta, Shutdown, SyncKind, Timestamp};

/// The bytes of the ring's own memory each operation index has for what the kernel reads after
/// the push (a peer's address, a timeout's time, a message's header) and, for a message
/// receive, writes before the final completion.
pub(crate) const SCRATCH: usize = 512;
const _: () = assert!(size_of::<MsgRoom>() <= SCRATCH, "a message fits an operation's scratch");
const _: () = assert!(align_of::<MsgRoom>() <= 8, "an operation's scratch is 8-aligned");

/// The most blocks one NVMe read or write moves: its block count is a zero-based 16-bit field.
const MAX_BLOCKS: u32 = 1 << 16;
/// NVM command set opcodes: Flush, Write, Read.
const NVM_FLUSH: u8 = 0x00;
const NVM_WRITE: u8 = 0x01;
const NVM_READ: u8 = 0x02;

/// What an operation's scratch holds for the kernel.
pub(crate) enum Scratch {
    /// Nothing.
    None,
    /// A socket address: the entry's `addr` points at it and its `off` is its length.
    Addr(RawAddr),
    /// An absolute `CLOCK_MONOTONIC` time: the entry's `addr` points at it.
    At(libc::timespec),
    /// A message send of `len` bytes at `bytes`: the entry's `addr` points at its header.
    Send {
        meta: SendMeta,
        to: Option<SocketAddr>,
        socket_v6: bool,
        bytes: NonNull<u8>,
        len: u32,
    },
    /// A message receive of at most `room` bytes: the entry's `addr` points at its header, which
    /// the kernel fills.
    Recv { room: u32 },
}

/// An operation checked and encoded, not yet booked.
pub(crate) struct Prepared {
    sqe: Sqe,
    book: OpBook,
    scratch: Scratch,
    /// An NVMe command, for the second half of a 128-byte entry.
    cmd: Option<NvmePassthru>,
}

/// An `Unsupported` for an operation `Host`'s ring does not run.
#[cold]
#[inline(never)]
fn not_run(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, what)
}

/// An `InvalidInput` naming why.
#[cold]
#[inline(never)]
fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

impl Prepared {
    /// An operation of entry `sqe` for `token`, holding and naming nothing.
    const fn new(sqe: Sqe, token: u64) -> Self {
        Self {
            sqe,
            book: OpBook::new(Owner::Program(token)),
            scratch: Scratch::None,
            cmd: None,
        }
    }

    /// An NVMe command for `token`, through `IORING_OP_URING_CMD`.
    fn nvme(cmd: NvmePassthru, token: u64) -> Self {
        let mut p = Self::new(
            Sqe {
                opcode: sqe::OP_URING_CMD,
                off: sqe::NVME_URING_CMD_IO,
                ..sqe::ZERO
            },
            token,
        );
        p.cmd = Some(cmd);
        p
    }

    /// The same, naming fixed-file entry `i`.
    const fn on(mut self, i: u32) -> Self {
        self.sqe.fd = i.cast_signed();
        self.sqe.flags |= sqe::F_FIXED_FILE;
        self.book.file = Some(i);
        self
    }

    /// The same, as the second or later operation of a chain: issued only once the one before
    /// it completes.
    pub(crate) const fn linked(mut self) -> Self {
        self.book.linked = true;
        self
    }

    /// The same, reading as `tag`.
    const fn tagged(mut self, tag: Tag) -> Self {
        self.book.tag = tag;
        self
    }
}

impl<K: Kernel> LibcRing<K> {
    /// Returns `file`'s entry once it is checked: this ring's, open at its generation.
    #[inline]
    fn entry_of(&self, file: &FixedFile) -> io::Result<u32> {
        let (i, generation, _) = self.identity.read_fixed_file(file)?;
        self.ledger.check_open(i, generation).map_err(refused)?;
        Ok(i)
    }

    /// Returns `file`'s entry once it is checked open and holding `namespace`'s device.
    fn nvme_entry(&self, file: &FixedFile, namespace: &NvmeNamespace) -> io::Result<u32> {
        let i = self.entry_of(file)?;
        if self.ledger.rdev(i) != Some(namespace.rdev()) {
            return Err(invalid("the namespace is another device's than the fixed file's"));
        }
        Ok(i)
    }

    /// Returns the start of operation index `k`'s run of the scratch.
    #[inline]
    fn scratch_at(&self, k: usize) -> *mut u8 {
        self.scratch.as_ptr().wrapping_add(k * SCRATCH)
    }

    /// Returns operation index `k`'s run of the scratch, as a message's room.
    ///
    /// # Safety
    ///
    /// `k` is an operation index: below the books' size, for which the scratch was mapped.
    #[inline]
    pub(crate) unsafe fn room_at(&self, k: usize) -> NonNull<MsgRoom> {
        // SAFETY: the scratch is mapped `SCRATCH` bytes for each index below the books' size,
        // and `k` is one (this function's contract): the run's start is inside the mapping.
        unsafe { self.scratch.add(k * SCRATCH) }.cast()
    }

    /// Returns slot `i`'s address, as the kernel reads it.
    #[inline]
    fn slot_addr(&self, i: u32) -> u64 {
        self.slot_at[i as usize].as_ptr().addr() as u64
    }

    /// Checks `op` against the books and encodes it, changing nothing; `left` reads the time left
    /// to a deadline on the world's clock.
    #[expect(clippy::too_many_lines, reason = "one arm per operation of the contract's table, each a few lines")]
    pub(crate) fn prepare(&self, op: &RingOp<'_>, left: impl FnOnce(Timestamp) -> Duration) -> io::Result<Prepared> {
        let token = op.token().0;
        let entry = |opcode| Sqe { opcode, ..sqe::ZERO };
        Ok(match *op.kind() {
            OpKind::Nop => Prepared::new(entry(sqe::OP_NOP), token),
            OpKind::Recv { file, group, multishot, .. } => {
                let g = self.identity.read_group(group)?;
                if usize::from(g) >= self.pools.len() {
                    return Err(invalid("no receive pool of this ring has that group"));
                }
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_RECV,
                        flags: sqe::F_BUFFER_SELECT,
                        ioprio: if multishot { sqe::RECV_MULTISHOT } else { 0 },
                        buf_index: g,
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?)
                .tagged(Tag::Recv);
                p.book.group = Some(g);
                p.book.multishot = multishot;
                p
            }
            OpKind::RecvMsg { file, group, .. } => {
                let g = self.identity.read_group(group)?;
                if usize::from(g) >= self.pools.len() {
                    return Err(invalid("no receive pool of this ring has that group"));
                }
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_RECVMSG,
                        flags: sqe::F_BUFFER_SELECT,
                        len: 1,
                        // A descriptor a peer attaches is closed by the completion; until then
                        // no `exec` may inherit it.
                        op_flags: libc::MSG_CMSG_CLOEXEC.cast_unsigned(),
                        buf_index: g,
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?)
                .tagged(Tag::RecvMsg);
                p.book.group = Some(g);
                p.scratch = Scratch::Recv { room: self.slot_len };
                p
            }
            OpKind::Send { file, ref slot, to, meta, .. } if to.is_some() || meta.is_some() => {
                let f = self.entry_of(file)?;
                let i = self.lent(slot)?;
                let meta = meta.unwrap_or_default();
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_SENDMSG,
                        len: 1,
                        op_flags: libc::MSG_NOSIGNAL.cast_unsigned(),
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(f);
                p.book.slot = Some(i);
                p.scratch = Scratch::Send {
                    meta,
                    to: to.or(meta.to),
                    socket_v6: self.ledger.family(f) == Some(IpFamily::V6),
                    bytes: self.slot_at[i as usize],
                    len: self.ledger.len(i),
                };
                p
            }
            OpKind::Send { file, ref slot, .. } => {
                let i = self.lent(slot)?;
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_SEND,
                        addr: self.slot_addr(i),
                        len: self.ledger.len(i),
                        op_flags: libc::MSG_NOSIGNAL.cast_unsigned(),
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?);
                p.book.slot = Some(i);
                p
            }
            OpKind::Accept { file, multishot, .. } => {
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_ACCEPT,
                        ioprio: if multishot { sqe::ACCEPT_MULTISHOT } else { 0 },
                        // No `SOCK_CLOEXEC`: an accept into the table makes no descriptor, and
                        // the kernel refuses the flag there (`EINVAL`).
                        file_index: sqe::FILE_INDEX_ALLOC,
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?)
                .tagged(Tag::Accept);
                p.book.multishot = multishot;
                p
            }
            OpKind::Connect { file, addr, .. } => {
                let mut p = Prepared::new(entry(sqe::OP_CONNECT), token).on(self.entry_of(file)?);
                p.scratch = Scratch::Addr(RawAddr::ip(addr));
                p
            }
            OpKind::Shutdown { file, how, .. } => {
                let how = match how {
                    Shutdown::Read => libc::SHUT_RD,
                    Shutdown::Write => libc::SHUT_WR,
                    Shutdown::Both => libc::SHUT_RDWR,
                };
                Prepared::new(
                    Sqe {
                        opcode: sqe::OP_SHUTDOWN,
                        len: how.cast_unsigned(),
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?)
            }
            OpKind::Read { file, offset, ref slot, flags, .. } | OpKind::Write { file, offset, ref slot, flags, .. } => {
                let i = self.lent(slot)?;
                let read = matches!(op.kind(), OpKind::Read { .. });
                let mut p = Prepared::new(
                    Sqe {
                        opcode: if read { sqe::OP_READ_FIXED } else { sqe::OP_WRITE_FIXED },
                        off: offset.unwrap_or(u64::MAX),
                        addr: self.slot_addr(i),
                        len: if read { self.slot_len } else { self.ledger.len(i) },
                        op_flags: flags.bits().cast_unsigned(),
                        #[expect(clippy::cast_possible_truncation, reason = "a slot's index is below 2^14 (`MAX_SLOTS`), its registered buffer's")]
                        buf_index: i as u16,
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?)
                .tagged(if read { Tag::Read } else { Tag::Plain });
                p.book.slot = Some(i);
                p
            }
            OpKind::Fsync { file, kind, .. } => Prepared::new(
                Sqe {
                    opcode: sqe::OP_FSYNC,
                    op_flags: if kind == SyncKind::Data { sqe::FSYNC_DATASYNC } else { 0 },
                    ..sqe::ZERO
                },
                token,
            )
            .on(self.entry_of(file)?),
            OpKind::SyncFileRange { file, offset, len, flags, .. } => Prepared::new(
                Sqe {
                    opcode: sqe::OP_SYNC_FILE_RANGE,
                    off: offset,
                    len: u32::try_from(len).map_err(|_| invalid("a ring's sync_file_range length is 32 bits"))?,
                    op_flags: flags.bits(),
                    ..sqe::ZERO
                },
                token,
            )
            .on(self.entry_of(file)?),
            OpKind::Poll { file, interest, multishot, .. } => {
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_POLL_ADD,
                        len: if multishot { sqe::POLL_ADD_MULTI } else { 0 },
                        op_flags: u32::from(events_of(interest)?.cast_unsigned()),
                        ..sqe::ZERO
                    },
                    token,
                )
                .on(self.entry_of(file)?)
                .tagged(Tag::Poll);
                p.book.multishot = multishot;
                p
            }
            OpKind::Timeout { deadline, .. } => {
                let mut p = Prepared::new(
                    Sqe {
                        opcode: sqe::OP_TIMEOUT,
                        fd: -1,
                        len: 1,
                        op_flags: sqe::TIMEOUT_ABS,
                        ..sqe::ZERO
                    },
                    token,
                )
                .tagged(Tag::Timeout);
                p.scratch = Scratch::At(after(raw::monotonic_now(), left(deadline)));
                p
            }
            OpKind::Cancel { target, .. } => {
                // No operation of the program's has a `user_data` of 0 (a generation starts at
                // 1), so a cancel of a token nothing carries answers `ENOENT`.
                let target = self.ledger.find(target.0).unwrap_or(0);
                Prepared::new(sqe::cancel_one(target, 0), token)
            }
            OpKind::CancelFixedFile { file, .. } => {
                let i = self.entry_of(file)?;
                let mut p = Prepared::new(sqe::cancel_fixed_file(i, 0), token);
                p.book.file = Some(i);
                p
            }
            OpKind::NvmeRead { .. } | OpKind::NvmeWrite { .. } | OpKind::NvmeFlush { .. } | OpKind::NvmeRaw { .. } if !self.big => {
                return Err(invalid("an NVMe operation needs a ring with `big_entries`"));
            }
            OpKind::NvmeRead { file, namespace, slba, ref slot, .. } | OpKind::NvmeWrite { file, namespace, slba, ref slot, .. } => {
                let f = self.nvme_entry(file, namespace)?;
                if namespace.metadata_size() != 0 {
                    return Err(not_run("an NVMe read or write on a namespace formatted with metadata"));
                }
                let i = self.lent(slot)?;
                let len = self.ledger.len(i);
                let lba = namespace.lba_size();
                if len == 0 || !len.is_multiple_of(lba) || len / lba > MAX_BLOCKS {
                    return Err(invalid("an NVMe transfer is 1 to 65,536 whole blocks"));
                }
                let read = matches!(op.kind(), OpKind::NvmeRead { .. });
                #[expect(clippy::cast_possible_truncation, reason = "the low and high words of the first block")]
                let cmd = NvmePassthru {
                    opcode: if read { NVM_READ } else { NVM_WRITE },
                    nsid: namespace.nsid(),
                    addr: self.slot_addr(i),
                    data_len: len,
                    cdw10: slba as u32,
                    cdw11: (slba >> 32) as u32,
                    // The block count is zero-based.
                    cdw12: len / lba - 1,
                    ..NvmePassthru::default()
                };
                let mut p = Prepared::nvme(cmd, token).on(f).tagged(if read { Tag::NvmeRead } else { Tag::Nvme });
                p.book.slot = Some(i);
                p
            }
            OpKind::NvmeFlush { file, namespace, .. } => {
                let f = self.nvme_entry(file, namespace)?;
                let cmd = NvmePassthru {
                    opcode: NVM_FLUSH,
                    nsid: namespace.nsid(),
                    ..NvmePassthru::default()
                };
                Prepared::nvme(cmd, token).on(f).tagged(Tag::Nvme)
            }
            OpKind::NvmeRaw { file, cmd, ref slot, .. } => {
                let f = self.entry_of(file)?;
                let nsid = self.ledger.nsid(f).ok_or_else(|| invalid("the fixed file is no NVMe namespace device"))?;
                let i = slot.as_ref().map(|s| self.lent(s)).transpose()?;
                let raw = NvmePassthru {
                    opcode: cmd.opcode,
                    nsid,
                    cdw2: cmd.cdw2,
                    cdw3: cmd.cdw3,
                    addr: i.map_or(0, |i| self.slot_addr(i)),
                    data_len: i.map_or(0, |i| self.ledger.len(i)),
                    cdw10: cmd.cdw10,
                    cdw11: cmd.cdw11,
                    cdw12: cmd.cdw12,
                    cdw13: cmd.cdw13,
                    cdw14: cmd.cdw14,
                    cdw15: cmd.cdw15,
                    timeout_ms: cmd.timeout_ms,
                    ..NvmePassthru::default()
                };
                let mut p = Prepared::nvme(raw, token).on(f).tagged(if i.is_some() { Tag::NvmeRead } else { Tag::Nvme });
                p.book.slot = i;
                p
            }
            _ => return Err(not_run("an operation this ring does not run")),
        })
    }

    /// Books `p` and writes its entry, linked to the next one with `link`; the caller checked
    /// there is room in the queue and the books.
    pub(crate) fn commit(&mut self, p: Prepared, link: bool) {
        let Prepared { mut sqe, book, scratch, cmd } = p;
        let user_data = self.ledger.begin(book);
        #[expect(clippy::cast_possible_truncation, reason = "the low 32 bits are the operation's index")]
        let k = user_data as u32 as usize;
        let at = self.scratch_at(k);
        match scratch {
            Scratch::None => {}
            Scratch::Addr(addr) => {
                // SAFETY: index `k`'s run of the scratch mapping (`k` is below the books' size,
                // for which it was mapped), the ring's alone: the operation booked there before
                // was finally completed, so the kernel reads it no more. The address's storage is
                // at most 128 bytes, within the run.
                unsafe { ptr::copy_nonoverlapping(addr.as_ptr().cast::<u8>(), at, size_of::<libc::sockaddr_storage>()) };
                sqe.addr = at.addr() as u64;
                sqe.off = u64::from(addr.len());
            }
            Scratch::At(ts) => {
                // SAFETY: as above; a `timespec` is 16 bytes, 8-aligned at the run's start.
                unsafe { ptr::write(at.cast::<libc::timespec>(), ts) };
                sqe.addr = at.addr() as u64;
            }
            Scratch::Send { meta, to, socket_v6, bytes, len } => {
                // SAFETY: `k` is the index the books just gave the operation.
                let room = unsafe { self.room_at(k) };
                // SAFETY: index `k`'s run, as above, holds a `MsgRoom` (asserted to fit, and
                // 8-aligned at the run's start); nothing reads it until the entry is published.
                unsafe { MsgRoom::put_send(room, &meta, to, socket_v6, bytes, len) };
                sqe.addr = room.addr().get() as u64;
            }
            Scratch::Recv { room: len } => {
                // SAFETY: as above.
                let room = unsafe { self.room_at(k) };
                // SAFETY: as above.
                unsafe { MsgRoom::put_recv(room, len) };
                sqe.addr = room.addr().get() as u64;
            }
        }
        sqe.user_data = user_data;
        if link {
            sqe.flags |= sqe::F_IO_LINK;
        }
        let filled = self.fill(&sqe, cmd.as_ref());
        debug_assert!(filled, "room was checked");
    }
}

/// `now` plus `d`, as an absolute `timespec`.
fn after(now: libc::timespec, d: Duration) -> libc::timespec {
    let nanos = now.tv_nsec + libc::c_long::from(d.subsec_nanos().cast_signed());
    let secs = now.tv_sec.saturating_add(libc::time_t::try_from(d.as_secs()).unwrap_or(libc::time_t::MAX));
    if nanos >= 1_000_000_000 {
        libc::timespec {
            tv_sec: secs.saturating_add(1),
            tv_nsec: nanos - 1_000_000_000,
        }
    } else {
        libc::timespec { tv_sec: secs, tv_nsec: nanos }
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::after;

    #[test]
    fn a_deadline_after_now_carries_its_nanoseconds_into_seconds() {
        let now = libc::timespec { tv_sec: 10, tv_nsec: 900_000_000 };
        let at = after(now, Duration::from_millis(250));
        assert_eq!((at.tv_sec, at.tv_nsec), (11, 150_000_000));
        let at = after(now, Duration::from_millis(50));
        assert_eq!((at.tv_sec, at.tv_nsec), (10, 950_000_000));
        let at = after(now, Duration::MAX);
        assert_eq!(at.tv_sec, libc::time_t::MAX, "a deadline past the clock's range saturates");
    }
}
