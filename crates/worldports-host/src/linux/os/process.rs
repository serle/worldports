//! Process groups, the eventfd, plain reads and writes, and opening a file of `/proc`.

use core::{ffi::c_int, num::NonZeroU64};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
};

use super::{check, owned};
use worldports::{EventfdFlags, Pgid, Pid};

/// `getpgid(2)`.
pub(crate) fn getpgid(pid: Pid) -> io::Result<Pgid> {
    // SAFETY: `getpgid` reads no memory of the caller's.
    let id = check(unsafe { libc::getpgid(pid.as_raw()) })?;
    Pgid::from_raw(id).ok_or_else(|| io::Error::from_raw_os_error(libc::ESRCH))
}

/// `getpgrp(2)`: the caller always has a group.
pub(crate) fn getpgrp() -> c_int {
    // SAFETY: `getpgrp` reads no memory and cannot fail.
    unsafe { libc::getpgrp() }
}

/// `setpgid(2)`.
pub(crate) fn setpgid(pid: Pid, pgid: Pgid) -> io::Result<()> {
    // SAFETY: `setpgid` reads no memory of the caller's.
    check(unsafe { libc::setpgid(pid.as_raw(), pgid.as_raw()) }).map(drop)
}

/// `eventfd(2)`, always non-blocking and close-on-exec.
pub(crate) fn eventfd2(initial: u32, flags: EventfdFlags) -> io::Result<OwnedFd> {
    let semaphore = if flags.contains(EventfdFlags::SEMAPHORE) { libc::EFD_SEMAPHORE } else { 0 };
    // SAFETY: `eventfd` reads no memory of the caller's.
    let fd = check(unsafe { libc::eventfd(initial, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC | semaphore) })?;
    // SAFETY: a descriptor the call just made, owned by no one else.
    unsafe { owned(fd) }
}

/// `read(2)` into `buf`: the bytes read.
pub(crate) fn read(fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is live and writable for its length, and the kernel writes at most that much.
    let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// `write(2)` of `buf`: the bytes written.
pub(crate) fn write(fd: BorrowedFd<'_>, buf: &[u8]) -> io::Result<usize> {
    // SAFETY: `buf` is live and readable for its length.
    let n = unsafe { libc::write(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// An eventfd's count from the eight bytes its read answers.
pub(crate) fn eventfd_count(bytes: [u8; 8]) -> Option<NonZeroU64> {
    NonZeroU64::new(u64::from_ne_bytes(bytes))
}
