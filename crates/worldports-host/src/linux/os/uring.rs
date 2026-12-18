//! The completion ring's calls: `io_uring_setup(2)`, `io_uring_register(2)` and
//! `io_uring_enter(2)`, and the kernel's structures they share with the ring.

use core::{
    ffi::{c_long, c_uint, c_void},
    ptr,
    ptr::NonNull,
};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
    vec::Vec,
};

use super::{check_long, owned_long};

/// The kernel's `struct io_sqring_offsets`: where each word of the submission ring lies in its
/// mapping.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SqRingOffsets {
    /// The kernel's head: the next entry it will read.
    pub head: u32,
    /// The ring's tail: one past the last entry published.
    pub tail: u32,
    /// The entry count less one.
    pub ring_mask: u32,
    /// The entry count.
    pub ring_entries: u32,
    /// The ring's flags word.
    pub flags: u32,
    /// The count of entries the kernel dropped.
    pub dropped: u32,
    /// The index array, which a ring set up with `IORING_SETUP_NO_SQARRAY` has none of.
    pub array: u32,
    /// Reserved.
    pub resv1: u32,
    /// The ring's address with `IORING_SETUP_NO_MMAP`, which the ring does not use.
    pub user_addr: u64,
}

/// The kernel's `struct io_cqring_offsets`: where each word of the completion ring lies in its
/// mapping.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CqRingOffsets {
    /// The ring's head: the next completion it will read.
    pub head: u32,
    /// The kernel's tail: one past the last completion it posted.
    pub tail: u32,
    /// The entry count less one.
    pub ring_mask: u32,
    /// The entry count.
    pub ring_entries: u32,
    /// The count of completions that overflowed.
    pub overflow: u32,
    /// The first completion entry.
    pub cqes: u32,
    /// The ring's flags word.
    pub flags: u32,
    /// Reserved.
    pub resv1: u32,
    /// The ring's address with `IORING_SETUP_NO_MMAP`, which the ring does not use.
    pub user_addr: u64,
}

/// The kernel's `struct io_uring_params`: what `io_uring_setup(2)` is asked for, and what it
/// answers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RingParams {
    /// The submission ring's entries, as made.
    pub sq_entries: u32,
    /// The completion ring's entries: asked with `IORING_SETUP_CQSIZE`, and as made.
    pub cq_entries: u32,
    /// The `IORING_SETUP_*` flags asked for.
    pub flags: u32,
    /// The polling thread's processor, with `IORING_SETUP_SQ_AFF`.
    pub sq_thread_cpu: u32,
    /// The polling thread's idle time, with `IORING_SETUP_SQPOLL`.
    pub sq_thread_idle: u32,
    /// The `IORING_FEAT_*` features the kernel answers.
    pub features: u32,
    /// A ring whose workers to share, with `IORING_SETUP_ATTACH_WQ`.
    pub wq_fd: u32,
    /// Reserved.
    pub resv: [u32; 3],
    /// The submission ring's layout.
    pub sq_off: SqRingOffsets,
    /// The completion ring's layout.
    pub cq_off: CqRingOffsets,
}

/// A change to a ring's registered tables that hands the kernel no memory: one
/// `io_uring_register(2)`.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum RingRegister<'a> {
    /// A fixed-file table of `count` empty entries (`IORING_REGISTER_FILES2`, sparse).
    SparseFiles {
        /// The entries.
        count: u32,
    },
    /// The entries the kernel fills with the sockets an `accept` takes
    /// (`IORING_REGISTER_FILE_ALLOC_RANGE`).
    FileAllocRange {
        /// The first.
        at: u32,
        /// How many.
        count: u32,
    },
    /// Fixed-file entry `at` set to `fd`, or emptied with `None` (`IORING_REGISTER_FILES_UPDATE2`).
    File {
        /// The entry.
        at: u32,
        /// The descriptor it takes its own reference to; `None` empties it.
        fd: Option<BorrowedFd<'a>>,
    },
    /// A registered-buffer table of `count` empty entries (`IORING_REGISTER_BUFFERS2`, sparse).
    SparseBuffers {
        /// The entries.
        count: u32,
    },
    /// Registered-buffer entry `at` emptied (`IORING_REGISTER_BUFFERS_UPDATE` with an empty
    /// iovec): the pages it pinned are released once no operation holds them. Made on a world's
    /// ring from outside its books, the entry stays counted as unpinning for good: the world
    /// empties its entries itself (`Os::ring_unregister_buffer`).
    EmptyBuffer {
        /// The entry.
        at: u32,
    },
    /// Buffer group `group`'s ring given up (`IORING_UNREGISTER_PBUF_RING`): the kernel reads it
    /// no more.
    UnregisterBufferRing {
        /// The group.
        group: u16,
    },
}

/// A change to a ring's registered tables that hands the kernel memory it keeps using: one
/// `io_uring_register(2)`.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum RingMemory {
    /// Registered buffers `at..at + count`, each `len` bytes, the first at `addr` and each after
    /// the last (`IORING_REGISTER_BUFFERS_UPDATE`).
    Buffers {
        /// The first buffer's entry.
        at: u32,
        /// The first buffer's address.
        addr: NonNull<u8>,
        /// Each buffer's length.
        len: u32,
        /// How many.
        count: u32,
    },
    /// Registered buffer `at`, `len` bytes at `addr`, tagged `tag` (`IORING_REGISTER_BUFFERS_UPDATE`
    /// with a tag): once the entry is replaced and no request holds the registration, the kernel
    /// unpins its pages and posts a completion whose `user_data` is `tag`. The kernel pins the
    /// pages for writing, so a read-only mapping is refused (`EFAULT`), and charges them to
    /// `RLIMIT_MEMLOCK` (`ENOMEM` past it).
    TaggedBuffer {
        /// The entry.
        at: u32,
        /// The buffer's address.
        addr: NonNull<u8>,
        /// Its length, at most 1 GiB.
        len: u32,
        /// The tag, not 0.
        tag: u64,
    },
    /// Buffer group `group`'s ring of `entries` entries at `addr`, from which the kernel picks a
    /// buffer per received message (`IORING_REGISTER_PBUF_RING`).
    BufferRing {
        /// The ring's address, page-aligned.
        addr: NonNull<u8>,
        /// Its entries, a power of two.
        entries: u32,
        /// The group's id.
        group: u16,
    },
}

/// `io_uring_setup(2)` of `entries` with `params`, which the kernel completes.
pub(crate) fn io_uring_setup(entries: u32, params: &mut RingParams) -> io::Result<OwnedFd> {
    // SAFETY: `params` is a live `io_uring_params` the kernel reads and writes for the call only.
    let fd = unsafe { libc::syscall(libc::SYS_io_uring_setup, c_long::from(entries), ptr::from_mut(params)) };
    // SAFETY: `fd` is the call's result: -1, or a new ring descriptor nobody else owns.
    unsafe { owned_long(fd) }
}

/// One `io_uring_register(2)` of `op` with `arg` and `nr`.
///
/// # Safety
///
/// `arg` is what `op` reads (or null where it reads nothing), live for the call; memory it names
/// is the caller's to hand to the kernel.
pub(super) unsafe fn register(ring: BorrowedFd<'_>, op: c_uint, arg: *const c_void, nr: c_uint) -> io::Result<u32> {
    // SAFETY: the caller's contract; the descriptor is borrowed, open for the call.
    let r = check_long(unsafe { libc::syscall(libc::SYS_io_uring_register, ring.as_raw_fd(), op, arg, nr) })?;
    Ok(u32::try_from(r).unwrap_or(u32::MAX))
}

/// The kernel's `struct io_uring_rsrc_register`.
#[repr(C)]
struct RsrcRegister {
    nr: u32,
    flags: u32,
    resv2: u64,
    data: u64,
    tags: u64,
}

/// The kernel's `struct io_uring_rsrc_update2`.
#[repr(C)]
struct RsrcUpdate {
    offset: u32,
    resv: u32,
    data: u64,
    tags: u64,
    nr: u32,
    resv2: u32,
}

/// The kernel's `struct io_uring_file_index_range`.
#[repr(C)]
struct FileIndexRange {
    off: u32,
    len: u32,
    resv: u64,
}

/// The kernel's `struct io_uring_buf_reg`.
#[repr(C)]
struct BufReg {
    ring_addr: u64,
    ring_entries: u32,
    bgid: u16,
    flags: u16,
    min_left: u32,
    resv: [u32; 5],
}

const IORING_REGISTER_FILES2: c_uint = 13;
const IORING_REGISTER_FILES_UPDATE2: c_uint = 14;
const IORING_REGISTER_BUFFERS2: c_uint = 15;
const IORING_REGISTER_BUFFERS_UPDATE: c_uint = 16;
const IORING_REGISTER_PBUF_RING: c_uint = 22;
const IORING_UNREGISTER_PBUF_RING: c_uint = 23;
const IORING_REGISTER_FILE_ALLOC_RANGE: c_uint = 25;
const IORING_RSRC_REGISTER_SPARSE: u32 = 1;

/// The size of `T` as a register call's `nr`.
fn size_of_arg<T>() -> c_uint {
    c_uint::try_from(size_of::<T>()).unwrap_or(c_uint::MAX)
}

/// `io_uring_register(2)` of `op`, which hands the kernel no memory.
pub(crate) fn io_uring_register(ring: BorrowedFd<'_>, op: RingRegister<'_>) -> io::Result<u32> {
    match op {
        RingRegister::SparseFiles { count } | RingRegister::SparseBuffers { count } => {
            let code = if matches!(op, RingRegister::SparseFiles { .. }) {
                IORING_REGISTER_FILES2
            } else {
                IORING_REGISTER_BUFFERS2
            };
            let reg = RsrcRegister {
                nr: count,
                flags: IORING_RSRC_REGISTER_SPARSE,
                resv2: 0,
                data: 0,
                tags: 0,
            };
            // SAFETY: `reg` is a live `io_uring_rsrc_register` naming no memory (sparse).
            unsafe { register(ring, code, (&raw const reg).cast(), size_of_arg::<RsrcRegister>()) }
        }
        RingRegister::FileAllocRange { at, count } => {
            let range = FileIndexRange { off: at, len: count, resv: 0 };
            // SAFETY: `range` is a live `io_uring_file_index_range`.
            unsafe { register(ring, IORING_REGISTER_FILE_ALLOC_RANGE, (&raw const range).cast(), 0) }
        }
        RingRegister::File { at, fd } => {
            let number: i32 = fd.map_or(-1, |fd| fd.as_raw_fd());
            let update = RsrcUpdate {
                offset: at,
                resv: 0,
                data: (&raw const number).addr() as u64,
                tags: 0,
                nr: 1,
                resv2: 0,
            };
            // SAFETY: `update` is a live `io_uring_rsrc_update2` naming one descriptor number
            // (`number`, live for the call), which the kernel reads and takes its own reference
            // to; `fd` is borrowed, open for the call.
            unsafe { register(ring, IORING_REGISTER_FILES_UPDATE2, (&raw const update).cast(), size_of_arg::<RsrcUpdate>()) }
        }
        RingRegister::EmptyBuffer { at } => {
            let empty = libc::iovec {
                iov_base: ptr::null_mut(),
                iov_len: 0,
            };
            let update = RsrcUpdate {
                offset: at,
                resv: 0,
                data: (&raw const empty).addr() as u64,
                tags: 0,
                nr: 1,
                resv2: 0,
            };
            // SAFETY: `update` is a live `io_uring_rsrc_update2` naming one live iovec, empty: it
            // hands the kernel no memory.
            unsafe { register(ring, IORING_REGISTER_BUFFERS_UPDATE, (&raw const update).cast(), size_of_arg::<RsrcUpdate>()) }
        }
        RingRegister::UnregisterBufferRing { group } => {
            let reg = BufReg {
                ring_addr: 0,
                ring_entries: 0,
                bgid: group,
                flags: 0,
                min_left: 0,
                resv: [0; 5],
            };
            // SAFETY: `reg` is a live `io_uring_buf_reg` naming no memory.
            unsafe { register(ring, IORING_UNREGISTER_PBUF_RING, (&raw const reg).cast(), 1) }
        }
    }
}

/// `io_uring_register(2)` of `op`, which hands the kernel memory it keeps.
///
/// # Safety
///
/// The memory `op` names stays mapped, and is the kernel's alone to write while an operation the
/// ring submitted may use it, until the ring gives it up (the ring's drop).
pub(crate) unsafe fn io_uring_register_memory(ring: BorrowedFd<'_>, op: RingMemory) -> io::Result<u32> {
    match op {
        RingMemory::Buffers { at, addr, len, count } => {
            let step = usize::try_from(len).unwrap_or(usize::MAX);
            let iovecs: Vec<libc::iovec> = (0..count)
                .map(|i| libc::iovec {
                    iov_base: addr.as_ptr().wrapping_add(step.wrapping_mul(i as usize)).cast(),
                    iov_len: step,
                })
                .collect();
            let update = RsrcUpdate {
                offset: at,
                resv: 0,
                data: iovecs.as_ptr().addr() as u64,
                tags: 0,
                nr: count,
                resv2: 0,
            };
            // SAFETY: `update` names `count` live iovecs; the memory they name is the caller's to
            // hand over (this function's contract).
            unsafe { register(ring, IORING_REGISTER_BUFFERS_UPDATE, (&raw const update).cast(), size_of_arg::<RsrcUpdate>()) }
        }
        RingMemory::TaggedBuffer { at, addr, len, tag } => {
            let iovec = libc::iovec {
                iov_base: addr.as_ptr().cast(),
                iov_len: len as usize,
            };
            let update = RsrcUpdate {
                offset: at,
                resv: 0,
                data: (&raw const iovec).addr() as u64,
                tags: (&raw const tag).addr() as u64,
                nr: 1,
                resv2: 0,
            };
            // SAFETY: `update` names one live iovec and one live tag; the memory the iovec names
            // is the caller's to hand over (this function's contract).
            unsafe { register(ring, IORING_REGISTER_BUFFERS_UPDATE, (&raw const update).cast(), size_of_arg::<RsrcUpdate>()) }
        }
        RingMemory::BufferRing { addr, entries, group } => {
            let reg = BufReg {
                ring_addr: addr.as_ptr().addr() as u64,
                ring_entries: entries,
                bgid: group,
                flags: 0,
                min_left: 0,
                resv: [0; 5],
            };
            // SAFETY: `reg` is a live `io_uring_buf_reg`; the ring it names is the caller's to
            // hand over (this function's contract).
            unsafe { register(ring, IORING_REGISTER_PBUF_RING, (&raw const reg).cast(), 1) }
        }
    }
}

/// The kernel's `struct io_uring_getevents_arg`.
#[repr(C)]
struct GeteventsArg {
    sigmask: u64,
    sigmask_sz: u32,
    min_wait_usec: u32,
    ts: u64,
}

/// `IORING_ENTER_GETEVENTS`.
const ENTER_GETEVENTS: c_uint = 1;
/// `IORING_ENTER_EXT_ARG`.
const ENTER_EXT_ARG: c_uint = 1 << 3;

/// What an enter asks of a ring's submission thread; a ring without one is entered with
/// [`SqThread::Leave`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SqThread {
    /// Nothing.
    Leave,
    /// To wake (`IORING_ENTER_SQ_WAKEUP`).
    Wake,
    /// To wake, and the enter to wait until it has freed a submission entry
    /// (`IORING_ENTER_SQ_WAIT`).
    MakeRoom,
}

impl SqThread {
    /// [`SqThread::Wake`] when `asleep`.
    #[inline]
    pub(crate) const fn woken(asleep: bool) -> Self {
        if asleep { Self::Wake } else { Self::Leave }
    }

    /// The enter's flags.
    #[inline]
    const fn flags(self) -> c_uint {
        match self {
            Self::Leave => 0,
            Self::Wake => 1 << 1,
            Self::MakeRoom => (1 << 1) | (1 << 2),
        }
    }
}

/// `io_uring_enter(2)`: submits `to_submit` entries, runs the completions due to this thread,
/// and waits until `wait_for` completions are ready or `timeout` passes (`ETIME` then). With
/// `wait_for` 0 it never waits. Returns how many entries the kernel took; `to_submit` itself on a
/// ring with a submission thread, which takes them.
pub(crate) fn io_uring_enter(ring: BorrowedFd<'_>, to_submit: u32, wait_for: u32, timeout: Option<&libc::timespec>, thread: SqThread) -> io::Result<u32> {
    let ts = timeout.copied().unwrap_or(libc::timespec { tv_sec: 0, tv_nsec: 0 });
    let arg = GeteventsArg {
        sigmask: 0,
        sigmask_sz: 0,
        min_wait_usec: 0,
        ts: if timeout.is_some() { (&raw const ts).addr() as u64 } else { 0 },
    };
    // SAFETY: `arg` is a live `io_uring_getevents_arg` naming a live `timespec` (or none) and no
    // signal mask; the descriptor is borrowed, open for the call.
    let r = unsafe {
        libc::syscall(
            libc::SYS_io_uring_enter,
            ring.as_raw_fd(),
            c_long::from(to_submit),
            c_long::from(wait_for),
            c_long::from(ENTER_GETEVENTS | ENTER_EXT_ARG | thread.flags()),
            (&raw const arg).cast::<c_void>(),
            size_of::<GeteventsArg>(),
        )
    };
    let n = check_long(r)?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// The kernel's `CLOCK_MONOTONIC` now: the clock an absolute ring timeout is read on.
pub(crate) fn monotonic_now() -> libc::timespec {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a live `timespec` the call writes; `CLOCK_MONOTONIC` always exists.
    let _ = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut ts) };
    ts
}
