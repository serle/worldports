//! The kernel calls `LibcOs` makes, one function each.

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_long, c_void},
    mem::MaybeUninit,
    ops::Range,
    ptr::{self, NonNull},
    sync::atomic::AtomicU32,
};
use std::{
    fs, io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd},
    string::String,
    sync::OnceLock,
    vec,
    vec::Vec,
};

mod clone;
mod drm;
mod epoll;
mod futex;
mod ioctl;
mod nvme;
mod process;
mod procmap;
mod uring;
mod vfio;
mod vfio_device;
mod zcrx;

pub(crate) use self::clone::{clone_vm, wait4};
pub(crate) use self::drm::{
    DMA_BUF_MAGIC, DRM_MAJOR, dma_buf_export_sync_file, dma_buf_import_sync_file, dma_buf_sync, sync_file_info, sync_file_merge, syncobj_create, syncobj_destroy, syncobj_eventfd,
    syncobj_fd_to_handle, syncobj_handle_to_fd, syncobj_query, syncobj_timeline_signal, syncobj_timeline_wait, syncobj_transfer,
};
pub use self::epoll::EpollCtl;
pub(crate) use self::epoll::{epoll_create1, epoll_ctl, epoll_pwait2};
pub(crate) use self::futex::{futex_wait_bitset, futex_wake_bitset, monotonic_after};
pub(crate) use self::ioctl::{dfl_port_dma_map, dfl_port_dma_unmap, iommufd_iova_ranges, iommufd_map, iommufd_option, iommufd_unmap, pagemap_scan, udmabuf_create, udmabuf_create_list};
pub(crate) use self::nvme::{NvmePassthru, nvme_identify, nvme_ns_id};
pub(crate) use self::process::{eventfd_count, eventfd2, getpgid, getpgrp, read, setpgid, write};
pub(crate) use self::procmap::procmap_query;
pub use self::uring::{CqRingOffsets, RingMemory, RingParams, RingRegister, SqRingOffsets};
pub(crate) use self::uring::{SqThread, io_uring_enter, io_uring_register, io_uring_register_memory, io_uring_setup, monotonic_now};
pub(crate) use self::vfio::{iommufd_map_file, vfio_device_dma_buf, vfio_map_dma, vfio_unmap_dma};
pub(crate) use self::vfio_device::{
    dfl_fme_port_pr, dfl_port_info, dfl_port_region_info, dfl_port_reset, dfl_port_set_irqs, iommufd_ioas_alloc, vfio_attach_iommufd, vfio_bind_iommufd, vfio_device_info, vfio_device_reset,
    vfio_irq_info, vfio_region_info, vfio_set_irqs, vfio_unmask_irqs,
};
pub(crate) use self::zcrx::io_uring_register_zcrx;
pub use self::zcrx::{ZcrxAreaRequest, ZcrxRegistered, ZcrxRequest};
use worldports::{CapSet, CpuSet, MemPolicy, MemPolicyFlags, NodeMask, Pthread, Rlimit, RlimitResource, SchedPolicy, Seals, Signal, ThreadMemPolicy, ThreadStack, Uname, WallClockId, WallTime};

/// A `-1` as the thread's `errno`.
pub(crate) fn check(r: c_int) -> io::Result<c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}
/// A `syscall`'s `-1` as the thread's `errno`.
pub(crate) fn check_long(r: c_long) -> io::Result<c_long> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}
/// Returns the descriptor a call just returned, owned; its `-1` as the thread's `errno`.
///
/// # Safety
///
/// `fd` is a call's result: `-1`, or a descriptor the call just made that nobody else owns.
pub(crate) unsafe fn owned(fd: c_int) -> io::Result<OwnedFd> {
    let fd = check(fd)?;
    // SAFETY: the caller's contract: a new descriptor nobody else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
/// Returns the descriptor a `syscall` just returned, owned, as [`owned`] does.
///
/// # Safety
///
/// As [`owned`]: `fd` is `-1` or a new descriptor nobody else owns.
pub(crate) unsafe fn owned_long(fd: c_long) -> io::Result<OwnedFd> {
    let fd = c_int::try_from(check_long(fd)?).map_err(|_| io::Error::from_raw_os_error(libc::EBADF))?;
    // SAFETY: the caller's contract, passed on.
    unsafe { owned(fd) }
}

/// `MAP_FIXED_NOREPLACE` (Linux 4.17).
pub(crate) const MAP_FIXED_NOREPLACE: c_int = 0x10_0000;
/// `MLOCK_ONFAULT`.
const MLOCK_ONFAULT: c_int = 1;
/// The system call numbers libc may lack; 462 is `mseal` on both supported architectures.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod nr {
    pub(super) const MSEAL: libc::c_long = 462;
}
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("worldports-host supports x86_64 and aarch64 Linux only (its raw system call numbers)");

/// `mmap(2)`.
///
/// # Safety
///
/// When `flags` holds `MAP_FIXED`, `[addr, addr + len)` is a run the caller owns, and no Rust
/// reference points into it: the new mapping replaces whatever was there. Without `MAP_FIXED` the
/// kernel picks the address or refuses (`MAP_FIXED_NOREPLACE`), and any input is sound.
pub(crate) unsafe fn mmap(addr: usize, len: usize, prot: c_int, flags: c_int, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
    let off = libc::off_t::try_from(offset).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    let raw = fd.map_or(-1, |f| f.as_raw_fd());
    // SAFETY: a new mapping. With `MAP_FIXED` the range is the caller's to replace (this fn's
    // `# Safety`); otherwise the kernel chooses the address or refuses an occupied one.
    let p = unsafe { libc::mmap(ptr::without_provenance_mut(addr), len, prot, flags, raw, off) };
    if p == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    NonNull::new(p.cast()).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM))
}

/// `munmap(2)` of `[ptr, ptr + len)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` lies in a run of pages the caller owns (a mapping's run or part of it), and
/// no Rust reference points into it.
pub(crate) unsafe fn munmap(ptr: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: the range is the caller's (this fn's `# Safety`), given up here.
    check(unsafe { libc::munmap(ptr.cast(), len) }).map(drop)
}

/// `mprotect(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` lies in a run of pages the caller owns (a mapping's run or part of it), and
/// no Rust reference points into it.
pub(crate) unsafe fn mprotect(ptr: *mut u8, len: usize, prot: c_int) -> io::Result<()> {
    // SAFETY: the range is the caller's and no Rust reference points into it (this fn's
    // `# Safety`), so a protection change can't invalidate one.
    check(unsafe { libc::mprotect(ptr.cast(), len, prot) }).map(drop)
}

/// `msync(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` lies in a run of pages the caller owns (a mapping's run or part of it), and
/// no Rust reference points into it.
pub(crate) unsafe fn msync(ptr: *mut u8, len: usize, flags: c_int) -> io::Result<()> {
    // SAFETY: the range is the caller's (this fn's `# Safety`); msync only reads it.
    check(unsafe { libc::msync(ptr.cast(), len, flags) }).map(drop)
}

/// `mseal(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` lies in a run of pages the caller owns (a mapping's run or part of it), and
/// no Rust reference points into it.
pub(crate) unsafe fn mseal(ptr: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: the range is the caller's (this fn's `# Safety`); sealing changes no memory.
    check_long(unsafe { libc::syscall(nr::MSEAL, ptr, len, 0_u64) }).map(drop)
}

/// `madvise(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` lies in a run of pages the caller owns (a mapping's run or part of it), and
/// no Rust reference points into it.
pub(crate) unsafe fn madvise(ptr: *mut u8, len: usize, advice: c_int) -> io::Result<()> {
    // SAFETY: the range is the caller's and no Rust reference points into it (this fn's
    // `# Safety`), so an advice that drops pages invalidates no value Rust relies on.
    check(unsafe { libc::madvise(ptr.cast(), len, advice) }).map(drop)
}

/// `process_madvise(2)` of `ranges` of the process `pidfd` names.
///
/// # Safety
///
/// When `advice` discards contents (`MADV_DONTNEED`, `_DONTNEED_LOCKED`, `_FREE`, `_REMOVE`) and
/// `pidfd` names this process, no Rust reference points into `ranges` and no memory Rust manages
/// lies in them ([`Os::process_madvise_discard`](crate::Os::process_madvise_discard)'s contract).
pub(crate) unsafe fn process_madvise(pidfd: BorrowedFd<'_>, ranges: &[(usize, usize)], advice: c_int) -> io::Result<usize> {
    let iov: Vec<libc::iovec> = ranges
        .iter()
        .map(|&(a, l)| libc::iovec {
            iov_base: ptr::without_provenance_mut(a),
            iov_len: l,
        })
        .collect();
    // SAFETY: `iov` is a live array of `iov.len()` iovecs, which the kernel only reads; what the
    // advice does to the memory they name is this fn's caller's to justify (its `# Safety`).
    let r = check_long(unsafe { libc::syscall(libc::SYS_process_madvise, pidfd.as_raw_fd(), iov.as_ptr(), iov.len(), advice, 0_u32) })?;
    usize::try_from(r).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// `mincore(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` is a range of addresses this process may name: it does not wrap past the top
/// of the address space. The call reads the page tables and writes only `out`; it changes no byte
/// and moves no page, so the range need not be a mapping's run the caller owns, and it may hold
/// live Rust values, a thread's stack included. A range that is not mapped is the kernel's
/// `ENOMEM`.
pub(crate) unsafe fn mincore(ptr: *mut u8, len: usize, out: &mut [u8]) -> io::Result<()> {
    let pages = len.div_ceil(page_size());
    if out.len() < pages {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    // SAFETY: the range is one this process may name (this fn's `# Safety`), and `mincore` writes
    // only `out`, which holds one byte per page.
    check(unsafe { libc::mincore(ptr.cast(), len, out.as_mut_ptr()) }).map(drop)
}

/// `mlock(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` is a range of addresses this process may name: it does not wrap past the top
/// of the address space. The call locks the pages in memory; it changes no byte and moves no page,
/// so the range need not be a mapping's run the caller owns, and it may hold live Rust values, a
/// thread's stack included. A range that is not mapped is the kernel's `ENOMEM`.
pub(crate) unsafe fn mlock(ptr: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: the range is one this process may name (this fn's `# Safety`); locking changes no
    // byte.
    check(unsafe { libc::mlock(ptr.cast(), len) }).map(drop)
}
/// `mlock2(2)`.
///
/// # Safety
///
/// As [`mlock`]'s.
pub(crate) unsafe fn mlock2(ptr: *mut u8, len: usize, on_fault: bool) -> io::Result<()> {
    let flags = if on_fault { MLOCK_ONFAULT } else { 0 };
    // SAFETY: as `mlock`.
    check_long(unsafe { libc::syscall(libc::SYS_mlock2, ptr, len, flags) }).map(drop)
}
/// `munlock(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` is a range of addresses this process may name: it does not wrap past the top
/// of the address space. The call unlocks the pages; it changes no byte and moves no page, so the
/// range need not be a mapping's run the caller owns, and it may hold live Rust values, a thread's
/// stack included. A range that is not mapped is the kernel's `ENOMEM`.
pub(crate) unsafe fn munlock(ptr: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: as `mlock`.
    check(unsafe { libc::munlock(ptr.cast(), len) }).map(drop)
}
/// `mlockall(2)`.
pub(crate) fn mlockall(flags: c_int) -> io::Result<()> {
    // SAFETY: changes no memory.
    check(unsafe { libc::mlockall(flags) }).map(drop)
}
/// `munlockall(2)`.
pub(crate) fn munlockall() -> io::Result<()> {
    // SAFETY: changes no memory.
    check(unsafe { libc::munlockall() }).map(drop)
}

/// The bits a node mask covers, for the kernel's `maxnode`.
fn maxnode(nodes: &NodeMask) -> usize {
    nodes.words().len() * 64 + 1
}

/// `mbind(2)`.
///
/// # Safety
///
/// `[ptr, ptr + len)` lies in a run of pages the caller owns (a mapping's run or part of it), and
/// no Rust reference points into it.
pub(crate) unsafe fn mbind(ptr: *mut u8, len: usize, policy: MemPolicy, nodes: &NodeMask, flags: u32) -> io::Result<()> {
    let words = nodes.words();
    let mask = if words.is_empty() { ptr::null() } else { words.as_ptr() };
    // SAFETY: the range is the caller's (this fn's `# Safety`); `mask` is null or `words.len()`
    // live words, which `maxnode` bounds.
    check_long(unsafe { libc::syscall(libc::SYS_mbind, ptr, len, policy.bits(), mask, maxnode(nodes), flags) }).map(drop)
}
/// `set_mempolicy(2)`: the mode and its flags in one word, as the kernel takes them.
pub(crate) fn set_mempolicy(policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
    let words = nodes.words();
    let mask = if words.is_empty() { ptr::null() } else { words.as_ptr() };
    // SAFETY: `mask` is null or `words.len()` live words, which `maxnode` bounds.
    check_long(unsafe { libc::syscall(libc::SYS_set_mempolicy, policy.bits() | flags.bits(), mask, maxnode(nodes)) }).map(drop)
}
/// `get_mempolicy(2)` of the calling thread: the answer's mode split from its flags.
pub(crate) fn get_mempolicy() -> io::Result<ThreadMemPolicy> {
    let mut mode: c_int = 0;
    let mut words = vec![0_u64; 16];
    // SAFETY: `mode` and `words` (16 words, 1024 bits) are live and writable; maxnode is 1024.
    check_long(unsafe { libc::syscall(libc::SYS_get_mempolicy, &raw mut mode, words.as_mut_ptr(), 1024_usize, 0_usize, 0_u32) })?;
    let all = MemPolicyFlags::STATIC_NODES | MemPolicyFlags::RELATIVE_NODES | MemPolicyFlags::NUMA_BALANCING;
    let policy = MemPolicy::from_bits(mode & !all.bits()).unwrap_or(MemPolicy::Default);
    while words.last() == Some(&0) {
        words.pop();
    }
    Ok(ThreadMemPolicy {
        policy,
        flags: MemPolicyFlags::from_bits_retain(mode & all.bits()),
        nodes: NodeMask::from_words(words),
    })
}
/// `move_pages(2)`.
pub(crate) fn move_pages(pid: c_int, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: c_int) -> io::Result<()> {
    if status.len() != pages.len() || nodes.is_some_and(|n| n.len() != pages.len()) {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let nodes_ptr = nodes.map_or(ptr::null(), <[i32]>::as_ptr);
    // SAFETY: `pages`, `nodes` and `status` are live arrays of `pages.len()` entries; the
    // kernel reads the first two and writes the third.
    check_long(unsafe { libc::syscall(libc::SYS_move_pages, pid, pages.len(), pages.as_ptr(), nodes_ptr, status.as_mut_ptr(), flags) }).map(drop)
}

/// `memfd_create(2)`.
pub(crate) fn memfd_create(name: &CStr, flags: u32) -> io::Result<OwnedFd> {
    // SAFETY: `name` is NUL-terminated.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), flags) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}
/// The `fcntl(2)` commands [`Kernel::fcntl`](crate::Kernel::fcntl) makes: each takes an
/// integer argument or none, never a pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fcntl {
    /// `F_GETFL`: the file status flags.
    GetFl,
    /// `F_SETFL` of these status flags (`O_*`): only the changeable ones take effect.
    SetFl(c_int),
    /// `F_GETFD`: the descriptor flags.
    GetFd,
    /// `F_ADD_SEALS` of these seals.
    AddSeals(Seals),
    /// `F_GET_SEALS`.
    GetSeals,
}
impl Fcntl {
    /// The command and its integer argument.
    const fn raw(self) -> (c_int, c_int) {
        match self {
            Self::GetFl => (libc::F_GETFL, 0),
            Self::SetFl(flags) => (libc::F_SETFL, flags),
            Self::GetFd => (libc::F_GETFD, 0),
            Self::AddSeals(seals) => (libc::F_ADD_SEALS, seals.bits()),
            Self::GetSeals => (libc::F_GET_SEALS, 0),
        }
    }
}
/// `fcntl(2)`.
pub(crate) fn fcntl(fd: BorrowedFd<'_>, command: Fcntl) -> io::Result<c_int> {
    let (cmd, arg) = command.raw();
    // SAFETY: `fd` is open for the call, and every `Fcntl` command takes an integer argument, so
    // the kernel reads or writes no memory at `arg`.
    check(unsafe { libc::fcntl(fd.as_raw_fd(), cmd, arg) })
}
/// `fcntl(2)` `F_DUPFD_CLOEXEC`.
pub(crate) fn dup_cloexec(fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    dup_cloexec_from(fd, 0)
}
/// `fcntl(2)` `F_DUPFD_CLOEXEC` to the lowest free number at or above `floor`.
pub(crate) fn dup_cloexec_from(fd: BorrowedFd<'_>, floor: c_int) -> io::Result<OwnedFd> {
    // SAFETY: `fd` is open for the call; `F_DUPFD_CLOEXEC` takes the lowest descriptor number as
    // an integer and returns a new descriptor.
    let fd = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, floor) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}
/// `dup(2)`.
pub(crate) fn dup(fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    // SAFETY: `fd` is open for the call; the duplicate is new.
    let fd = unsafe { libc::dup(fd.as_raw_fd()) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}
/// `memfd_secret(2)`, close-on-exec.
pub(crate) fn memfd_secret() -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::syscall(libc::SYS_memfd_secret, libc::O_CLOEXEC) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned_long(fd) }
}
/// `kcmp(2)` `KCMP_FILE` of two descriptors of this process.
pub(crate) fn kcmp_file(a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<Ordering> {
    let pid = getpid();
    // SAFETY: no pointer argument; both descriptors are open for the call.
    let r = check_long(unsafe { libc::syscall(libc::SYS_kcmp, pid, pid, 0_i32, a.as_raw_fd(), b.as_raw_fd()) })?;
    Ok(match r {
        0 => Ordering::Equal,
        1 => Ordering::Less,
        _ => Ordering::Greater,
    })
}
/// `fcntl(2)` `F_GETFD` of a descriptor number this process may have closed: `EBADF` then.
pub(crate) fn fcntl_getfd_number(fd: RawFd) -> io::Result<c_int> {
    // SAFETY: `F_GETFD` reads the flags of a number, open or not, and passes no memory.
    check(unsafe { libc::fcntl(fd, libc::F_GETFD) })
}
/// `kcmp(2)` `KCMP_FILE` of a descriptor of this process and a number it may have closed.
pub(crate) fn kcmp_file_number(a: BorrowedFd<'_>, b: RawFd) -> io::Result<Ordering> {
    let pid = getpid();
    // SAFETY: no pointer argument; `a` is open for the call, and `kcmp` only looks `b` up in the
    // descriptor table (`EBADF` when it names nothing).
    let r = check_long(unsafe { libc::syscall(libc::SYS_kcmp, pid, pid, 0_i32, a.as_raw_fd(), b) })?;
    Ok(match r {
        0 => Ordering::Equal,
        1 => Ordering::Less,
        _ => Ordering::Greater,
    })
}
/// `close(2)`, its answer seen.
pub(crate) fn close(fd: OwnedFd) -> io::Result<()> {
    let raw: RawFd = fd.into_raw_fd();
    // SAFETY: `raw` was owned by `fd`, given up here; closed once.
    check(unsafe { libc::close(raw) }).map(drop)
}

/// `clock_gettime(2)` of a wall clock. Linux answers every clock id it names, so the call cannot
/// fail; a reading outside an `i64` of nanoseconds (after 2262) is clamped.
pub(crate) fn clock_gettime(clock: WallClockId) -> WallTime {
    let id = match clock {
        WallClockId::Tai => libc::CLOCK_TAI,
        _ => libc::CLOCK_REALTIME,
    };
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `clock_gettime` writes one `timespec` through its second argument.
    unsafe { libc::clock_gettime(id, &raw mut ts) };
    WallTime::from_unix_nanos(ts.tv_sec.saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec))
}
/// `getpid(2)`.
pub(crate) fn getpid() -> c_int {
    // SAFETY: no argument; always succeeds.
    unsafe { libc::getpid() }
}
/// `getppid(2)`.
pub(crate) fn getppid() -> c_int {
    // SAFETY: no argument; always succeeds.
    unsafe { libc::getppid() }
}
/// `gettid(2)`.
pub(crate) fn gettid() -> c_int {
    // SAFETY: no argument; always succeeds.
    unsafe { libc::gettid() }
}
/// `pidfd_open(2)`.
pub(crate) fn pidfd_open(pid: c_int) -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0_u32) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned_long(fd) }
}
/// `pidfd_open(2)` of thread `tid` (`PIDFD_THREAD`).
pub(crate) fn pidfd_open_thread(tid: c_int) -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, tid, libc::PIDFD_THREAD) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned_long(fd) }
}
/// `sched_yield(2)`, which cannot fail on Linux.
pub(crate) fn sched_yield() {
    // SAFETY: no argument.
    unsafe { libc::sched_yield() };
}
/// `kill(2)`.
pub(crate) fn kill(pid: c_int, signal: Signal) -> io::Result<()> {
    // SAFETY: no pointer argument.
    check(unsafe { libc::kill(pid, signal.raw()) }).map(drop)
}
/// The `prctl(2)` options [`Kernel::prctl`](crate::Kernel::prctl) sets and reads: each takes an
/// integer argument, or (`SetName`) a buffer the option itself holds, never a caller's pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Prctl {
    /// `PR_SET_MEMORY_MERGE`: KSM for the whole process, on or off.
    SetMemoryMerge(bool),
    /// `PR_GET_MEMORY_MERGE`.
    GetMemoryMerge,
    /// `PR_SET_THP_DISABLE`: transparent huge pages off for the process, or back on.
    SetThpDisable(bool),
    /// `PR_GET_THP_DISABLE`.
    GetThpDisable,
    /// `PR_SET_PDEATHSIG`: the signal the process gets when its creating thread ends; `None`
    /// clears it.
    SetPdeathsig(Option<Signal>),
    /// `PR_SET_NAME`: the calling thread's name, NUL-terminated in 16 bytes.
    SetName([u8; 16]),
}
impl Prctl {
    /// The option and its integer argument.
    fn raw(self) -> (c_int, libc::c_ulong) {
        match self {
            Self::SetMemoryMerge(on) => (libc::PR_SET_MEMORY_MERGE, libc::c_ulong::from(on)),
            Self::GetMemoryMerge => (libc::PR_GET_MEMORY_MERGE, 0),
            Self::SetThpDisable(on) => (libc::PR_SET_THP_DISABLE, libc::c_ulong::from(on)),
            Self::GetThpDisable => (libc::PR_GET_THP_DISABLE, 0),
            Self::SetPdeathsig(signal) => (libc::PR_SET_PDEATHSIG, signal.map_or(0, |s| libc::c_ulong::from(s.raw().cast_unsigned()))),
            // `prctl` passes the name's buffer itself.
            Self::SetName(_) => (libc::PR_SET_NAME, 0),
        }
    }
}
/// `prctl(2)`.
pub(crate) fn prctl(option: Prctl) -> io::Result<c_int> {
    if let Prctl::SetName(name) = option {
        // SAFETY: `name` is a NUL-terminated 16-byte buffer, live across the call, which the
        // kernel only reads.
        return check(unsafe { libc::prctl(libc::PR_SET_NAME, name.as_ptr(), 0_u64, 0_u64, 0_u64) });
    }
    let (option, arg) = option.raw();
    // SAFETY: every other `Prctl` option takes an integer argument (or none), so the kernel reads or
    // writes no memory at `arg`.
    check(unsafe { libc::prctl(option, arg, 0_u64, 0_u64, 0_u64) })
}
/// `pthread_self(3)`.
pub(crate) fn pthread_self() -> Pthread {
    // SAFETY: no argument; the calling thread's handle.
    Pthread::new(unsafe { libc::pthread_self() })
}
/// `[stack.addr + range.start, stack.addr + range.end)`: `range` of a thread's stack as an address
/// and length, or `EINVAL` when it is not inside the stack or its end passes the top of the address
/// space (a `ThreadStack` is plain data, so its `addr` and `len` may be anything).
pub(crate) fn stack_range(stack: &ThreadStack, range: &Range<usize>) -> io::Result<(*mut u8, usize)> {
    let einval = || io::Error::from_raw_os_error(libc::EINVAL);
    if range.start > range.end || range.end > stack.len {
        return Err(einval());
    }
    let start = stack.addr.checked_add(range.start).ok_or_else(einval)?;
    stack.addr.checked_add(range.end).ok_or_else(einval)?;
    Ok((ptr::without_provenance_mut(start), range.end - range.start))
}
/// `pthread_getattr_np(3)` and `pthread_attr_getstack(3)` of the calling thread.
pub(crate) fn thread_stack() -> io::Result<ThreadStack> {
    let mut attr = MaybeUninit::<libc::pthread_attr_t>::uninit();
    // SAFETY: no argument; the calling thread's handle.
    let me = unsafe { libc::pthread_self() };
    // SAFETY: `attr` is writable; the call initialises it on success.
    let r = unsafe { libc::pthread_getattr_np(me, attr.as_mut_ptr()) };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    let (mut addr, mut len) = (ptr::null_mut::<c_void>(), 0_usize);
    // SAFETY: `attr` was initialised above; `addr` and `len` are writable.
    let r = unsafe { libc::pthread_attr_getstack(attr.as_ptr(), &raw mut addr, &raw mut len) };
    // SAFETY: `attr` was initialised above and is destroyed once.
    unsafe { libc::pthread_attr_destroy(attr.as_mut_ptr()) };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    Ok(ThreadStack { addr: addr.addr(), len })
}

/// A `uname` field as text.
fn field(f: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = f.iter().take_while(|c| **c != 0).map(|c| c.to_ne_bytes()[0]).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}
/// `uname(2)`.
pub(crate) fn uname() -> io::Result<Uname> {
    let mut u = MaybeUninit::<libc::utsname>::uninit();
    // SAFETY: `u` is writable; the call fills it on success.
    check(unsafe { libc::uname(u.as_mut_ptr()) })?;
    // SAFETY: `uname` returned 0, so it filled `u`.
    let u = unsafe { u.assume_init() };
    Ok(Uname {
        sysname: field(&u.sysname),
        nodename: field(&u.nodename),
        release: field(&u.release),
        version: field(&u.version),
        machine: field(&u.machine),
    })
}
/// A kernel limit as an `Rlimit` value.
fn limit(v: libc::rlim_t) -> Option<u64> {
    (v != libc::RLIM_INFINITY).then_some(v)
}
/// `getrlimit(2)`.
pub(crate) fn getrlimit(resource: RlimitResource) -> io::Result<Rlimit> {
    let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `r` is writable.
    check(unsafe { libc::getrlimit(resource.bits(), &raw mut r) })?;
    Ok(Rlimit {
        soft: limit(r.rlim_cur),
        hard: limit(r.rlim_max),
    })
}
/// `setrlimit(2)`.
pub(crate) fn setrlimit(resource: RlimitResource, l: Rlimit) -> io::Result<()> {
    let r = libc::rlimit {
        rlim_cur: l.soft.unwrap_or(libc::RLIM_INFINITY),
        rlim_max: l.hard.unwrap_or(libc::RLIM_INFINITY),
    };
    // SAFETY: `r` is a live value the kernel reads.
    check(unsafe { libc::setrlimit(resource.bits(), &raw const r) }).map(drop)
}
/// `geteuid(2)`.
pub(crate) fn geteuid() -> u32 {
    // SAFETY: no argument; always succeeds.
    unsafe { libc::geteuid() }
}
/// `getuid(2)`.
pub(crate) fn getuid() -> u32 {
    // SAFETY: no argument; always succeeds.
    unsafe { libc::getuid() }
}
/// The kernel's `struct __user_cap_header_struct`.
#[repr(C)]
struct CapHeader {
    version: u32,
    pid: c_int,
}
/// The kernel's `struct __user_cap_data_struct`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}
/// `capget(2)` of the calling thread: its effective set.
pub(crate) fn capget() -> io::Result<CapSet> {
    let mut header = CapHeader { version: 0x2008_0522, pid: 0 };
    let mut data = [CapData::default(); 2];
    // SAFETY: `header` and `data` (two entries, version 3's size) are live and writable.
    check_long(unsafe { libc::syscall(libc::SYS_capget, &raw mut header, data.as_mut_ptr()) })?;
    Ok(CapSet::from_bits(u64::from(data[0].effective) | u64::from(data[1].effective) << 32))
}

/// The words of a kernel CPU mask (`cpu_set_t`'s 1024 bits).
const CPU_WORDS: usize = 16;
/// A `CpuSet` as the kernel's mask words.
fn cpu_words(set: &CpuSet) -> [u64; CPU_WORDS] {
    let mut w = [0_u64; CPU_WORDS];
    for c in set.cpus() {
        if let Some(word) = w.get_mut(c as usize / 64) {
            *word |= 1 << (c % 64);
        }
    }
    w
}
/// `sched_setaffinity(2)`.
pub(crate) fn sched_setaffinity(pid: c_int, set: &CpuSet) -> io::Result<()> {
    let w = cpu_words(set);
    // SAFETY: `w` is a live mask of the size passed, laid out as the kernel's `cpu_set_t`.
    check(unsafe { libc::sched_setaffinity(pid, size_of_val(&w), w.as_ptr().cast()) }).map(drop)
}
/// `sched_getaffinity(2)`.
pub(crate) fn sched_getaffinity(pid: c_int) -> io::Result<CpuSet> {
    let mut w = [0_u64; CPU_WORDS];
    // SAFETY: `w` is a live, writable mask of the size passed.
    check(unsafe { libc::sched_getaffinity(pid, size_of_val(&w), w.as_mut_ptr().cast()) })?;
    Ok(CpuSet::of((0..u32::try_from(CPU_WORDS * 64).unwrap_or(1024)).filter(|c| w[*c as usize / 64] >> (c % 64) & 1 == 1)))
}
/// `sched_setscheduler(2)`.
pub(crate) fn sched_setscheduler(pid: c_int, policy: SchedPolicy, priority: c_int) -> io::Result<()> {
    let p = libc::sched_param { sched_priority: priority };
    // SAFETY: `p` is a live `sched_param` the kernel reads.
    check(unsafe { libc::sched_setscheduler(pid, policy.bits(), &raw const p) }).map(drop)
}
/// `sched_getscheduler(2)`.
pub(crate) fn sched_getscheduler(pid: c_int) -> io::Result<SchedPolicy> {
    // SAFETY: no pointer argument.
    let r = check(unsafe { libc::sched_getscheduler(pid) })?;
    SchedPolicy::from_bits(r).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))
}
/// `sched_getcpu(3)`.
pub(crate) fn sched_getcpu() -> io::Result<u32> {
    // SAFETY: no argument.
    let r = check(unsafe { libc::sched_getcpu() })?;
    u32::try_from(r).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}
/// `setpriority(2)` of one process or thread.
pub(crate) fn setpriority(pid: c_int, nice: c_int) -> io::Result<()> {
    let who = libc::id_t::try_from(pid).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: no pointer argument.
    check(unsafe { libc::setpriority(libc::PRIO_PROCESS, who, nice) }).map(drop)
}

/// The huge page size `MAP_HUGETLB` with no size named maps: the machine's default
/// (`Hugepagesize` of `/proc/meminfo`), read once per process; `None` when the kernel has no
/// huge pages, and then `MAP_HUGETLB` is refused by the kernel itself.
pub(crate) fn default_huge_page() -> Option<usize> {
    static DEFAULT: OnceLock<Option<usize>> = OnceLock::new();
    *DEFAULT.get_or_init(|| {
        let meminfo = fs::read_to_string("/proc/meminfo").ok()?;
        let kib = meminfo.lines().find_map(|l| l.strip_prefix("Hugepagesize:"))?.trim().strip_suffix("kB")?.trim().parse::<usize>().ok()?;
        kib.checked_mul(1024)
    })
}

/// The page size the kernel maps by.
pub(crate) fn page_size() -> usize {
    // SAFETY: no pointer argument.
    usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096)
}

/// `getrandom(2)`.
pub(crate) fn getrandom(buf: &mut [u8], flags: u32) -> io::Result<usize> {
    // SAFETY: `buf` is writable for its length.
    let r = unsafe { libc::getrandom(buf.as_mut_ptr().cast(), buf.len(), flags) };
    usize::try_from(r).map_err(|_| io::Error::last_os_error())
}

/// `futex(FUTEX_WAIT)` on a shared word, with a relative timeout.
pub(crate) fn futex_wait(word: &AtomicU32, expected: u32, timeout: Option<&libc::timespec>) -> io::Result<()> {
    let tp = timeout.map_or(ptr::null(), ptr::from_ref);
    // SAFETY: `word` is a live, aligned `u32` for the call; `tp` is null or a live `timespec`. A
    // shared (non-private) futex, so a word in shared memory works.
    check_long(unsafe { libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAIT, expected, tp) }).map(drop)
}
/// `ppoll(2)` of `fds`, waiting at most `timeout` (`None`: no limit), with the signal mask as it is.
pub(crate) fn poll(fds: &mut [libc::pollfd], timeout: Option<&libc::timespec>) -> io::Result<usize> {
    let tp = timeout.map_or(ptr::null(), ptr::from_ref);
    let n = libc::nfds_t::try_from(fds.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: `fds` is a live, writable array of `n` `pollfd`s, each descriptor one the caller
    // keeps open for the call; `tp` is null or a live `timespec`; a null mask leaves the signal
    // mask alone.
    let r = check(unsafe { libc::ppoll(fds.as_mut_ptr(), n, tp, ptr::null()) })?;
    Ok(usize::try_from(r).unwrap_or(0))
}
/// `futex(FUTEX_WAKE)` of up to `n` waiters.
pub(crate) fn futex_wake(word: &AtomicU32, n: u32) -> u32 {
    let n = i32::try_from(n).unwrap_or(i32::MAX);
    // SAFETY: `word` is a live, aligned `u32`; FUTEX_WAKE reads nothing else.
    let r = unsafe { libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAKE, n) };
    u32::try_from(r).unwrap_or(0)
}

/// `ftruncate(2)`.
pub(crate) fn ftruncate(fd: BorrowedFd<'_>, len: u64) -> io::Result<()> {
    let len = libc::off_t::try_from(len).map_err(|_| io::Error::from_raw_os_error(libc::EFBIG))?;
    // SAFETY: `fd` is open for the call; no pointer argument.
    check(unsafe { libc::ftruncate(fd.as_raw_fd(), len) }).map(drop)
}

#[cfg(test)]
mod tests {
    use core::ops::Range;

    use super::stack_range;
    use worldports::ThreadStack;

    /// A range whose start or end passes the top of the address space is refused, not wrapped
    /// round to its bottom.
    #[test]
    fn a_stack_range_past_the_top_of_the_address_space_is_einval() {
        let top = ThreadStack { addr: usize::MAX - 4095, len: 8192 };
        let ranges: [Range<usize>; 4] = [0..8192, 4096..4097, 4095..4096, 4094..4095];
        let refused = ranges.map(|r| stack_range(&top, &r).is_err_and(|e| e.raw_os_error() == Some(libc::EINVAL)));
        assert_eq!(refused, [true, true, true, false]);
        let (p, len) = stack_range(&top, &(4094..4095)).expect("the last byte but one of the address space");
        assert_eq!((p.addr(), len), (usize::MAX - 1, 1));
    }
}
