//! A ring's operations: [`RingOp`], one operation by value with the caller's [`Token`], and
//! [`OpKind`], what a world's own ring reads of it.

use core::{fmt, sync::atomic::AtomicU32};
use std::net::SocketAddr;

use super::{AnyThread, FixedFile, FixedSlice, Group, NvmeCmd, NvmeNamespace, RingIssuer, Slot, ZcrxQueue};
use crate::Timestamp;
use crate::world::{
    Interest, SendMeta, Shutdown, Token,
    hand_back::{Discard, sealed},
    storage::{RwFlags, SyncRangeFlags},
};

/// What a ring `fsync` makes durable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SyncKind {
    /// The data and every piece of metadata (`fsync(2)`).
    #[default]
    All,
    /// The data, and the metadata needed to read it back, such as the size (`fdatasync(2)`).
    Data,
}

/// One ring operation, pushed by value with `Os::ring_push` or `Os::ring_push_chain`: its kind,
/// whose operands are claims, and the caller's [`Token`], which its completion answers.
///
/// An operation that carries a slot owns the slot's claim, and a refused push hands the operation
/// back whole; [`RingOp::into_slot`] takes the slot out to give it back. An operation borrows each
/// [`FixedFile`] it names, so the fixed file cannot be unregistered under it:
///
/// ```compile_fail,E0505
/// use worldports::{FixedFile, RingIdentity, RingOp, SyncKind, Token};
///
/// fn unregister(file: FixedFile) {}
/// let ring = RingIdentity::new();
/// let file = ring.fixed_file(0, 0, None);
/// let op = RingOp::fsync(&file, SyncKind::Data, Token(2));
/// unregister(file);
/// drop(op);
/// ```
#[must_use = "an operation is pushed, or its slot given back"]
pub struct RingOp<'f, I: RingIssuer = AnyThread> {
    kind: OpKind<'f, I>,
    token: Token,
}

/// What a [`RingOp`] does, with its operands as public fields: what a world's own ring reads
/// through [`RingOp::kind`] before it decides, and takes apart with [`RingOp::into_parts`] once it
/// accepts the operation.
///
/// A world in another crate matches with a final `_` arm that refuses what it does not model with
/// `Unsupported`, handing the operation back: an operation added later breaks no world's build.
#[non_exhaustive]
#[derive(Debug)]
pub enum OpKind<'f, I: RingIssuer = AnyThread> {
    /// A receive on a registered socket into a slot the kernel picks from `group`; with
    /// `multishot`, a completion per message until it ends.
    #[non_exhaustive]
    Recv {
        /// The socket.
        file: &'f FixedFile<I>,
        /// The receive pool.
        group: Group,
        /// Completes once per message.
        multishot: bool,
    },
    /// A zero-copy receive on a registered socket from `queue`'s area, one completion per piece
    /// until it ends.
    #[non_exhaustive]
    RecvZc {
        /// The socket.
        file: &'f FixedFile<I>,
        /// The zero-copy receive queue the socket's flow is steered to.
        queue: &'f ZcrxQueue,
    },
    /// A receive with the sender and what arrived beside the bytes.
    #[non_exhaustive]
    RecvMsg {
        /// The socket.
        file: &'f FixedFile<I>,
        /// The receive pool.
        group: Group,
    },
    /// A send of the slot's bytes.
    #[non_exhaustive]
    Send {
        /// The socket.
        file: &'f FixedFile<I>,
        /// The filled slot.
        slot: Slot<I>,
        /// The destination, for an unconnected socket.
        to: Option<SocketAddr>,
        /// What goes beside the bytes.
        meta: Option<SendMeta>,
    },
    /// An accept into the fixed-file table's accept range; with `multishot`, a completion per
    /// connection until it ends.
    #[non_exhaustive]
    Accept {
        /// The listener.
        file: &'f FixedFile<I>,
        /// Completes once per connection.
        multishot: bool,
    },
    /// A connect of a socket made without connecting.
    #[non_exhaustive]
    Connect {
        /// The socket.
        file: &'f FixedFile<I>,
        /// The peer.
        addr: SocketAddr,
    },
    /// A shutdown of one or both directions.
    #[non_exhaustive]
    Shutdown {
        /// The socket.
        file: &'f FixedFile<I>,
        /// Which directions.
        how: Shutdown,
    },
    /// A read into the slot.
    #[non_exhaustive]
    Read {
        /// The file.
        file: &'f FixedFile<I>,
        /// The offset, or `None` for a stream.
        offset: Option<u64>,
        /// The slot the bytes go to, up to its whole length.
        slot: Slot<I>,
        /// The per-call flags.
        flags: RwFlags,
    },
    /// A write of the slot's bytes.
    #[non_exhaustive]
    Write {
        /// The file.
        file: &'f FixedFile<I>,
        /// The offset, or `None` for a stream.
        offset: Option<u64>,
        /// The filled slot.
        slot: Slot<I>,
        /// The per-call flags.
        flags: RwFlags,
    },
    /// A read into a slice of the caller's registered range (`IORING_OP_READ_FIXED`).
    #[non_exhaustive]
    ReadFixed {
        /// The file.
        file: &'f FixedFile<I>,
        /// The file offset.
        offset: u64,
        /// Where the bytes go, its whole length.
        slice: FixedSlice,
        /// The per-call flags.
        flags: RwFlags,
    },
    /// A write of a slice of the caller's registered range (`IORING_OP_WRITE_FIXED`).
    #[non_exhaustive]
    WriteFixed {
        /// The file.
        file: &'f FixedFile<I>,
        /// The file offset.
        offset: u64,
        /// The bytes written, its whole length.
        slice: FixedSlice,
        /// The per-call flags.
        flags: RwFlags,
    },
    /// An `fsync` or `fdatasync`.
    #[non_exhaustive]
    Fsync {
        /// The file.
        file: &'f FixedFile<I>,
        /// What it makes durable.
        kind: SyncKind,
    },
    /// Writeback of a range, never a durability point.
    #[non_exhaustive]
    SyncFileRange {
        /// The file.
        file: &'f FixedFile<I>,
        /// The range's start.
        offset: u64,
        /// The range's length; 0 is to the end of the file.
        len: u64,
        /// What it does.
        flags: SyncRangeFlags,
    },
    /// A readiness poll; with `multishot`, a completion per readiness change.
    #[non_exhaustive]
    Poll {
        /// The descriptor.
        file: &'f FixedFile<I>,
        /// What to wait for.
        interest: Interest,
        /// Completes once per change.
        multishot: bool,
    },
    /// An NVMe read into the slot.
    #[non_exhaustive]
    NvmeRead {
        /// The namespace's character device.
        file: &'f FixedFile<I>,
        /// The namespace, read from that device.
        namespace: &'f NvmeNamespace,
        /// The first block.
        slba: u64,
        /// The slot, whose length is the transfer's.
        slot: Slot<I>,
    },
    /// An NVMe write of the slot's bytes.
    #[non_exhaustive]
    NvmeWrite {
        /// The namespace's character device.
        file: &'f FixedFile<I>,
        /// The namespace, read from that device.
        namespace: &'f NvmeNamespace,
        /// The first block.
        slba: u64,
        /// The filled slot, whose length is the transfer's.
        slot: Slot<I>,
    },
    /// An NVMe flush of the device's volatile write cache.
    #[non_exhaustive]
    NvmeFlush {
        /// The namespace's character device.
        file: &'f FixedFile<I>,
        /// The namespace, read from that device.
        namespace: &'f NvmeNamespace,
    },
    /// Any NVMe command, whose memory effect its maker vouched for.
    #[non_exhaustive]
    NvmeRaw {
        /// The namespace's character device.
        file: &'f FixedFile<I>,
        /// The command.
        cmd: NvmeCmd,
        /// The slot for its data.
        slot: Option<Slot<I>>,
    },
    /// A completion at `deadline` on the world's clock.
    #[non_exhaustive]
    Timeout {
        /// When it completes.
        deadline: Timestamp,
    },
    /// A wait for a wake of a word, while it holds `expected`.
    #[non_exhaustive]
    FutexWait {
        /// The word, which a world reads at the push or keeps by its address: the borrow ends with
        /// the push.
        word: &'f AtomicU32,
        /// The value it waits against.
        expected: u32,
    },
    /// A wake of at most `n` waiters of a word.
    #[non_exhaustive]
    FutexWake {
        /// The word, by its address.
        word: &'f AtomicU32,
        /// The most waiters woken.
        n: u32,
    },
    /// A cancel of the operation pushed with `target`.
    #[non_exhaustive]
    Cancel {
        /// The token of the operation to cancel.
        target: Token,
    },
    /// A cancel of every operation naming a fixed file.
    #[non_exhaustive]
    CancelFixedFile {
        /// The fixed file.
        file: &'f FixedFile<I>,
    },
    /// Nothing: a completion as soon as the kernel takes it.
    Nop,
}

impl<I: RingIssuer> fmt::Debug for RingOp<'_, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RingOp").field("kind", &self.kind).field("token", &self.token).finish()
    }
}

impl<'f, I: RingIssuer> RingOp<'f, I> {
    /// An operation of `kind` for `token`.
    const fn of(kind: OpKind<'f, I>, token: Token) -> Self {
        Self { kind, token }
    }

    /// Returns a receive on socket `file` into a slot the kernel picks from `group`.
    #[inline]
    pub const fn recv(file: &'f FixedFile<I>, group: Group, token: Token) -> Self {
        Self::of(OpKind::Recv { file, group, multishot: false }, token)
    }

    /// Returns a multishot receive on socket `file`: a completion per message, each in a slot the
    /// kernel picks from `group`, until one answers `more() == false` (an error, or an empty pool).
    #[inline]
    pub const fn recv_multishot(file: &'f FixedFile<I>, group: Group, token: Token) -> Self {
        Self::of(OpKind::Recv { file, group, multishot: true }, token)
    }

    /// Returns a zero-copy receive on socket `file` (`IORING_OP_RECV_ZC`, multishot): each
    /// completion lends a piece of `queue`'s area ([`Completion::take_zcrx`](crate::Completion::take_zcrx)),
    /// until one answers `more() == false`. The socket's flow must be steered to the queue's
    /// interface queue; a piece that arrived elsewhere is copied in by the kernel, which ends the
    /// receive with an error when it cannot. On a queue whose area is a dma-buf, a completion's
    /// [`bytes`](crate::Completion::bytes) is empty: the host has no view of device memory.
    #[inline]
    pub const fn recv_zc(file: &'f FixedFile<I>, queue: &'f ZcrxQueue, token: Token) -> Self {
        Self::of(OpKind::RecvZc { file, queue }, token)
    }

    /// Returns a receive on socket `file` whose completion also lends what arrived beside the
    /// bytes, the sender included (`Completion::meta`).
    #[inline]
    pub const fn recv_msg(file: &'f FixedFile<I>, group: Group, token: Token) -> Self {
        Self::of(OpKind::RecvMsg { file, group }, token)
    }

    /// Returns a send of `slot`'s bytes on socket `file`.
    #[inline]
    pub const fn send(file: &'f FixedFile<I>, slot: Slot<I>, token: Token) -> Self {
        Self::of(OpKind::Send { file, slot, to: None, meta: None }, token)
    }

    /// Returns a send of `slot`'s bytes to `addr` on socket `file`.
    #[inline]
    pub const fn send_to(file: &'f FixedFile<I>, slot: Slot<I>, addr: SocketAddr, token: Token) -> Self {
        Self::of(
            OpKind::Send {
                file,
                slot,
                to: Some(addr),
                meta: None,
            },
            token,
        )
    }

    /// Returns a send of `slot`'s bytes on socket `file` with `meta` beside them: a destination,
    /// a source address, an ECN codepoint, a segment size.
    #[inline]
    pub const fn send_msg(file: &'f FixedFile<I>, slot: Slot<I>, meta: SendMeta, token: Token) -> Self {
        Self::of(
            OpKind::Send {
                file,
                slot,
                to: None,
                meta: Some(meta),
            },
            token,
        )
    }

    /// Returns an accept on listener `file` into the fixed-file table's accept range; the
    /// completion lends the new socket's `FixedFile` (`Completion::take_fixed_file`).
    #[inline]
    pub const fn accept(file: &'f FixedFile<I>, token: Token) -> Self {
        Self::of(OpKind::Accept { file, multishot: false }, token)
    }

    /// Returns a multishot accept on listener `file`: a completion per connection.
    #[inline]
    pub const fn accept_multishot(file: &'f FixedFile<I>, token: Token) -> Self {
        Self::of(OpKind::Accept { file, multishot: true }, token)
    }

    /// Returns a connect of socket `file`, made with `Net::tcp_socket`, to `addr`.
    #[inline]
    pub const fn connect(file: &'f FixedFile<I>, addr: SocketAddr, token: Token) -> Self {
        Self::of(OpKind::Connect { file, addr }, token)
    }

    /// Returns a shutdown of socket `file`'s directions `how`.
    #[inline]
    pub const fn shutdown(file: &'f FixedFile<I>, how: Shutdown, token: Token) -> Self {
        Self::of(OpKind::Shutdown { file, how }, token)
    }

    /// Returns a read of `file` at `offset` (`None` for a stream) into `slot`, up to its whole
    /// length.
    #[inline]
    pub const fn read(file: &'f FixedFile<I>, offset: Option<u64>, slot: Slot<I>, flags: RwFlags, token: Token) -> Self {
        Self::of(OpKind::Read { file, offset, slot, flags }, token)
    }

    /// Returns a write of `slot`'s bytes to `file` at `offset` (`None` for a stream).
    #[inline]
    pub const fn write(file: &'f FixedFile<I>, offset: Option<u64>, slot: Slot<I>, flags: RwFlags, token: Token) -> Self {
        Self::of(OpKind::Write { file, offset, slot, flags }, token)
    }

    /// Returns a read of `file` at `offset` into `slice`, its whole length. The completion hands
    /// the slice back ([`Completion::take_fixed_slice`](super::Completion::take_fixed_slice)).
    ///
    /// # Safety
    ///
    /// From the push of the operation until its completion is reaped, the kernel may write the
    /// slice's bytes at any moment: no Rust reference points into them, and nothing else reads
    /// or writes them, for that long.
    #[expect(unsafe_code, reason = "a contract: the kernel writes the slice's bytes until the completion is reaped")]
    #[inline]
    pub const unsafe fn read_fixed(file: &'f FixedFile<I>, offset: u64, slice: FixedSlice, flags: RwFlags, token: Token) -> Self {
        Self::of(OpKind::ReadFixed { file, offset, slice, flags }, token)
    }

    /// Returns a write of `slice`, its whole length, to `file` at `offset`. The completion hands
    /// the slice back.
    ///
    /// # Safety
    ///
    /// From the push of the operation until its completion is reaped, the kernel may read the
    /// slice's bytes at any moment: no mutable Rust reference points into them, and nothing
    /// writes them, for that long.
    #[expect(unsafe_code, reason = "a contract: the kernel reads the slice's bytes until the completion is reaped")]
    #[inline]
    pub const unsafe fn write_fixed(file: &'f FixedFile<I>, offset: u64, slice: FixedSlice, flags: RwFlags, token: Token) -> Self {
        Self::of(OpKind::WriteFixed { file, offset, slice, flags }, token)
    }

    /// Returns an `fsync` of `file`, or an `fdatasync` with [`SyncKind::Data`].
    #[inline]
    pub const fn fsync(file: &'f FixedFile<I>, kind: SyncKind, token: Token) -> Self {
        Self::of(OpKind::Fsync { file, kind }, token)
    }

    /// Returns writeback of `len` bytes of `file` from `offset` (0: to the end of the file):
    /// never a durability point. The length is 32 bits, as the submission entry's is.
    #[inline]
    pub const fn sync_file_range(file: &'f FixedFile<I>, offset: u64, len: u32, flags: SyncRangeFlags, token: Token) -> Self {
        Self::of(OpKind::SyncFileRange { file, offset, len: len as u64, flags }, token)
    }

    /// Returns a poll of `file` for `interest`: one completion, whose `readiness()` is what was
    /// ready.
    #[inline]
    pub const fn poll_add(file: &'f FixedFile<I>, interest: Interest, token: Token) -> Self {
        Self::of(OpKind::Poll { file, interest, multishot: false }, token)
    }

    /// Returns a multishot poll of `file` for `interest`: a completion per readiness change.
    #[inline]
    pub const fn poll_multishot(file: &'f FixedFile<I>, interest: Interest, token: Token) -> Self {
        Self::of(OpKind::Poll { file, interest, multishot: true }, token)
    }

    /// Returns an NVMe read of `slot`'s length from block `slba` of `namespace`, through its
    /// character device `file`. The block count is the slot's length over the namespace's block
    /// size, so the device moves exactly the slot.
    #[inline]
    pub const fn nvme_read(file: &'f FixedFile<I>, namespace: &'f NvmeNamespace, slba: u64, slot: Slot<I>, token: Token) -> Self {
        Self::of(OpKind::NvmeRead { file, namespace, slba, slot }, token)
    }

    /// Returns an NVMe write of `slot`'s bytes to block `slba` of `namespace`, through its
    /// character device `file`.
    #[inline]
    pub const fn nvme_write(file: &'f FixedFile<I>, namespace: &'f NvmeNamespace, slba: u64, slot: Slot<I>, token: Token) -> Self {
        Self::of(OpKind::NvmeWrite { file, namespace, slba, slot }, token)
    }

    /// Returns an NVMe flush of `namespace`, through its character device `file`: a successful
    /// completion makes durable every write the namespace completed before the flush was pushed.
    #[inline]
    pub const fn nvme_flush(file: &'f FixedFile<I>, namespace: &'f NvmeNamespace, token: Token) -> Self {
        Self::of(OpKind::NvmeFlush { file, namespace }, token)
    }

    /// Returns NVMe command `cmd` through the namespace's character device `file`, with `slot`
    /// for its data. The ring sets the namespace, the data address and length from the slot, and
    /// zero metadata.
    ///
    /// # Safety
    ///
    /// The command moves at most the slot's length (no data when `slot` is `None`), in the
    /// direction its opcode states; it moves no metadata; and it is a command of the NVM set whose
    /// only memory effect is that transfer.
    #[expect(unsafe_code, reason = "a promise the compiler cannot check: the `# Safety` section states it")]
    #[inline]
    pub const unsafe fn nvme_raw(file: &'f FixedFile<I>, cmd: NvmeCmd, slot: Option<Slot<I>>, token: Token) -> Self {
        Self::of(OpKind::NvmeRaw { file, cmd, slot }, token)
    }

    /// Returns a timeout: it completes at `deadline` on the world's clock, with `TimedOut`.
    #[inline]
    pub const fn timeout(deadline: Timestamp, token: Token) -> Self {
        Self::of(OpKind::Timeout { deadline }, token)
    }

    /// Returns a wait on `word` while it holds `expected` (`IORING_OP_FUTEX_WAIT`): it completes
    /// with `Ok` at a wake of the word, by [`Os::futex_wake`](crate::Os::futex_wake) of any process
    /// that shares it or by [`RingOp::futex_wake`], and with `WouldBlock` when the word held another
    /// value as the kernel took the wait. As with any futex, look at the word again after either.
    ///
    /// The kernel knows the word by its address, until the operation completes: keep it where it
    /// is until then. A word gone earlier harms no memory, as the kernel only reads it, but the
    /// wait may then end with `EFAULT`, at another word's wake, or only by its cancel.
    #[inline]
    pub const fn futex_wait(word: &'f AtomicU32, expected: u32, token: Token) -> Self {
        Self::of(OpKind::FutexWait { word, expected }, token)
    }

    /// Returns a wake of at most `n` waiters of `word` (`IORING_OP_FUTEX_WAKE`), whose completion
    /// answers how many it woke: the waits of [`Os::futex_wait_by`](crate::Os::futex_wait_by) and
    /// of [`RingOp::futex_wait`] alike.
    #[inline]
    pub const fn futex_wake(word: &'f AtomicU32, n: u32, token: Token) -> Self {
        Self::of(OpKind::FutexWake { word, n }, token)
    }

    /// Returns a cancel of the operation pushed with token `target`.
    #[inline]
    pub const fn cancel(target: Token, token: Token) -> Self {
        Self::of(OpKind::Cancel { target }, token)
    }

    /// Returns a cancel of every operation naming `file`; the file stays registered.
    #[inline]
    pub const fn cancel_fixed_file(file: &'f FixedFile<I>, token: Token) -> Self {
        Self::of(OpKind::CancelFixedFile { file }, token)
    }

    /// Returns an operation that does nothing and completes once the kernel takes it.
    #[inline]
    pub const fn nop(token: Token) -> Self {
        Self::of(OpKind::Nop, token)
    }

    /// Returns what the operation does, for a world to check before it decides.
    #[inline]
    #[must_use]
    pub const fn kind(&self) -> &OpKind<'f, I> {
        &self.kind
    }

    /// Returns the caller's token.
    #[inline]
    #[must_use]
    pub const fn token(&self) -> Token {
        self.token
    }

    /// Takes the operation apart: what a world does once it accepts it.
    #[inline]
    #[must_use]
    pub fn into_parts(self) -> (OpKind<'f, I>, Token) {
        (self.kind, self.token)
    }

    /// Returns the slot the operation carries, if any: what a program gives back when it
    /// abandons a refused operation.
    #[inline]
    #[must_use]
    pub fn into_slot(self) -> Option<Slot<I>> {
        match self.kind {
            OpKind::Send { slot, .. } | OpKind::Read { slot, .. } | OpKind::Write { slot, .. } | OpKind::NvmeRead { slot, .. } | OpKind::NvmeWrite { slot, .. } => Some(slot),
            OpKind::NvmeRaw { slot, .. } => slot,
            _ => None,
        }
    }

    /// Returns the slot the operation carries, if any, by reference.
    #[inline]
    #[must_use]
    pub const fn slot(&self) -> Option<&Slot<I>> {
        match &self.kind {
            OpKind::Send { slot, .. } | OpKind::Read { slot, .. } | OpKind::Write { slot, .. } | OpKind::NvmeRead { slot, .. } | OpKind::NvmeWrite { slot, .. } => Some(slot),
            OpKind::NvmeRaw { slot, .. } => slot.as_ref(),
            _ => None,
        }
    }

    /// Returns the slice of the caller's registered range the operation names, if any.
    #[inline]
    #[must_use]
    pub const fn fixed_slice(&self) -> Option<&FixedSlice> {
        match &self.kind {
            OpKind::ReadFixed { slice, .. } | OpKind::WriteFixed { slice, .. } => Some(slice),
            _ => None,
        }
    }

    /// Takes the slice of the caller's registered range out of the operation, if it names one.
    #[inline]
    #[must_use]
    pub fn into_fixed_slice(self) -> Option<FixedSlice> {
        match self.kind {
            OpKind::ReadFixed { slice, .. } | OpKind::WriteFixed { slice, .. } => Some(slice),
            _ => None,
        }
    }

    /// Returns the fixed file the operation names, if any.
    #[inline]
    #[must_use]
    pub const fn file(&self) -> Option<&'f FixedFile<I>> {
        match self.kind {
            OpKind::Recv { file, .. }
            | OpKind::RecvZc { file, .. }
            | OpKind::RecvMsg { file, .. }
            | OpKind::Send { file, .. }
            | OpKind::Accept { file, .. }
            | OpKind::Connect { file, .. }
            | OpKind::Shutdown { file, .. }
            | OpKind::Read { file, .. }
            | OpKind::Write { file, .. }
            | OpKind::ReadFixed { file, .. }
            | OpKind::WriteFixed { file, .. }
            | OpKind::Fsync { file, .. }
            | OpKind::SyncFileRange { file, .. }
            | OpKind::Poll { file, .. }
            | OpKind::NvmeRead { file, .. }
            | OpKind::NvmeWrite { file, .. }
            | OpKind::NvmeFlush { file, .. }
            | OpKind::NvmeRaw { file, .. }
            | OpKind::CancelFixedFile { file } => Some(file),
            OpKind::Timeout { .. } | OpKind::FutexWait { .. } | OpKind::FutexWake { .. } | OpKind::Cancel { .. } | OpKind::Nop => None,
        }
    }

    /// Whether the operation completes more than once: a multishot receive, accept or poll.
    #[inline]
    #[must_use]
    pub const fn multishot(&self) -> bool {
        matches!(
            self.kind,
            OpKind::Recv { multishot: true, .. } | OpKind::Accept { multishot: true, .. } | OpKind::Poll { multishot: true, .. }
        )
    }
}

impl<I: RingIssuer> sealed::Sealed for RingOp<'_, I> {
    #[track_caller]
    fn give_up(self) {
        if let Some(slot) = self.into_slot() {
            sealed::Sealed::give_up(slot);
        }
    }
}
impl<I: RingIssuer> Discard for RingOp<'_, I> {}
