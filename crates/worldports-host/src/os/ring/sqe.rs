//! The kernel's submission and completion entries, as the ring writes and reads them.

/// The kernel's `struct io_uring_sqe`, its first 64 bytes: a 128-byte entry carries an NVMe
/// command in the 80 bytes from [`Sqe::addr3`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sqe {
    pub(crate) opcode: u8,
    pub(crate) flags: u8,
    pub(crate) ioprio: u16,
    pub(crate) fd: i32,
    /// The offset, or `addr2`, or a command's `cmd_op`.
    pub(crate) off: u64,
    /// The address, or a cancel's `user_data`.
    pub(crate) addr: u64,
    pub(crate) len: u32,
    /// The opcode's flags: `rw_flags`, `msg_flags`, `fsync_flags`, `cancel_flags`, …
    pub(crate) op_flags: u32,
    pub(crate) user_data: u64,
    /// The registered buffer's index, or the buffer group.
    pub(crate) buf_index: u16,
    pub(crate) personality: u16,
    /// The fixed-file index an `accept` fills (`file_index`), or a socket address's length.
    pub(crate) file_index: u32,
    pub(crate) addr3: u64,
    pub(crate) pad: u64,
}

const _: () = assert!(size_of::<Sqe>() == 64, "a submission entry is 64 bytes");

/// The kernel's `struct io_uring_cqe`, its first 16 bytes: a 32-byte entry carries two more
/// words, an NVMe completion's result among them.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cqe {
    pub(crate) user_data: u64,
    pub(crate) res: i32,
    pub(crate) flags: u32,
}

const _: () = assert!(size_of::<Cqe>() == 16, "a completion entry is 16 bytes");

/// `IORING_OP_NOP`.
pub(crate) const OP_NOP: u8 = 0;
/// `IORING_OP_FSYNC`.
pub(crate) const OP_FSYNC: u8 = 3;
/// `IORING_OP_READ_FIXED`.
pub(crate) const OP_READ_FIXED: u8 = 4;
/// `IORING_OP_WRITE_FIXED`.
pub(crate) const OP_WRITE_FIXED: u8 = 5;
/// `IORING_OP_POLL_ADD`.
pub(crate) const OP_POLL_ADD: u8 = 6;
/// `IORING_OP_SYNC_FILE_RANGE`.
pub(crate) const OP_SYNC_FILE_RANGE: u8 = 8;
/// `IORING_OP_SENDMSG`.
pub(crate) const OP_SENDMSG: u8 = 9;
/// `IORING_OP_RECVMSG`.
pub(crate) const OP_RECVMSG: u8 = 10;
/// `IORING_OP_TIMEOUT`.
pub(crate) const OP_TIMEOUT: u8 = 11;
/// `IORING_OP_ACCEPT`.
pub(crate) const OP_ACCEPT: u8 = 13;
/// `IORING_OP_ASYNC_CANCEL`.
pub(crate) const OP_ASYNC_CANCEL: u8 = 14;
/// `IORING_OP_CONNECT`.
pub(crate) const OP_CONNECT: u8 = 16;
/// `IORING_OP_SEND`.
pub(crate) const OP_SEND: u8 = 26;
/// `IORING_OP_RECV`.
pub(crate) const OP_RECV: u8 = 27;
/// `IORING_OP_RECV_ZC`.
pub(crate) const OP_RECV_ZC: u8 = 58;
/// `IORING_OP_URING_CMD`.
pub(crate) const OP_URING_CMD: u8 = 46;
/// `NVME_URING_CMD_IO`: `_IOWR('N', 0x80, struct nvme_uring_cmd)`, a command's `cmd_op`.
pub(crate) const NVME_URING_CMD_IO: u64 = 0xC048_4E80;
/// The offset of a 128-byte entry's command (`cmd`), past which an NVMe command is written.
pub(crate) const CMD_AT: usize = 48;
/// `IORING_OP_SHUTDOWN`.
pub(crate) const OP_SHUTDOWN: u8 = 34;
/// `IORING_OP_FUTEX_WAIT`.
pub(crate) const OP_FUTEX_WAIT: u8 = 51;
/// `IORING_OP_FUTEX_WAKE`.
pub(crate) const OP_FUTEX_WAKE: u8 = 52;
/// `FUTEX2_SIZE_U32`, a futex operation's `fd`: a 32-bit word, shared between processes as the
/// waits of `Os::futex_wait_by` are.
pub(crate) const FUTEX_U32: i32 = 2;
/// `FUTEX_BITSET_MATCH_ANY`, a futex operation's mask, in its `addr3`.
pub(crate) const FUTEX_ANY: u64 = 0xFFFF_FFFF;

/// `IOSQE_FIXED_FILE`: `fd` is an index of the ring's fixed-file table.
pub(crate) const F_FIXED_FILE: u8 = 1;
/// `IOSQE_IO_LINK`: the next entry runs only once this one completes in full.
pub(crate) const F_IO_LINK: u8 = 1 << 2;
/// `IOSQE_BUFFER_SELECT`: the kernel picks the buffer from the entry's group.
pub(crate) const F_BUFFER_SELECT: u8 = 1 << 5;

/// `IORING_RECV_MULTISHOT`, in a receive's `ioprio`.
pub(crate) const RECV_MULTISHOT: u16 = 1 << 1;
/// `IORING_ACCEPT_MULTISHOT`, in an accept's `ioprio`.
pub(crate) const ACCEPT_MULTISHOT: u16 = 1;
/// `IORING_POLL_ADD_MULTI`, in a poll's `len`.
pub(crate) const POLL_ADD_MULTI: u32 = 1;
/// `IORING_FSYNC_DATASYNC`.
pub(crate) const FSYNC_DATASYNC: u32 = 1;
/// `IORING_TIMEOUT_ABS`: the timeout is an absolute `CLOCK_MONOTONIC` time.
pub(crate) const TIMEOUT_ABS: u32 = 1;
/// `IORING_FILE_INDEX_ALLOC`: an accept takes an empty entry of the table's accept range.
pub(crate) const FILE_INDEX_ALLOC: u32 = u32::MAX;

/// `IORING_ASYNC_CANCEL_ALL`: every match, and 0 when none.
const CANCEL_ALL: u32 = 1;
/// `IORING_ASYNC_CANCEL_FD`: matched by descriptor.
const CANCEL_FD: u32 = 1 << 1;
/// `IORING_ASYNC_CANCEL_ANY`: every request.
const CANCEL_ANY: u32 = 1 << 2;
/// `IORING_ASYNC_CANCEL_FD_FIXED`: the descriptor is a fixed-file index.
const CANCEL_FD_FIXED: u32 = 1 << 3;

/// `IORING_CQE_F_BUFFER`: the upper 16 bits are the picked buffer's id.
pub(crate) const CQE_F_BUFFER: u32 = 1;
/// `IORING_CQE_F_MORE`: the operation completes again.
pub(crate) const CQE_F_MORE: u32 = 1 << 1;

/// A cancel of every operation naming fixed-file entry `index`, for `user_data`: the ring's own,
/// from an unregister. The file stays in its entry.
pub(crate) const fn cancel_fixed_file(index: u32, user_data: u64) -> Sqe {
    Sqe {
        opcode: OP_ASYNC_CANCEL,
        #[expect(clippy::cast_possible_wrap, reason = "an entry index is below the table's size, at most 2^21")]
        fd: index as i32,
        op_flags: CANCEL_ALL | CANCEL_FD | CANCEL_FD_FIXED,
        user_data,
        ..ZERO
    }
}

/// A cancel of the one operation whose `user_data` is `target`.
pub(crate) const fn cancel_one(target: u64, user_data: u64) -> Sqe {
    Sqe {
        opcode: OP_ASYNC_CANCEL,
        fd: -1,
        addr: target,
        user_data,
        ..ZERO
    }
}

/// A cancel of every operation in flight, for `user_data`: the ring's drop.
pub(crate) const fn cancel_all(user_data: u64) -> Sqe {
    Sqe {
        opcode: OP_ASYNC_CANCEL,
        fd: -1,
        op_flags: CANCEL_ALL | CANCEL_ANY,
        user_data,
        ..ZERO
    }
}

/// An empty entry.
pub(crate) const ZERO: Sqe = Sqe {
    opcode: OP_NOP,
    flags: 0,
    ioprio: 0,
    fd: 0,
    off: 0,
    addr: 0,
    len: 0,
    op_flags: 0,
    user_data: 0,
    buf_index: 0,
    personality: 0,
    file_index: 0,
    addr3: 0,
    pad: 0,
};
