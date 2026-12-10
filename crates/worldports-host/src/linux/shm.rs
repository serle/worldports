//! The C library's POSIX shared-memory calls `PosixShm` makes: `shm_open` and `shm_unlink`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::ffi::{CStr, c_int};
use std::{io, os::fd::OwnedFd};

use super::os::{check, owned};

/// `shm_open(name, flags, mode)`, close-on-exec, read and write: a new region when `create`
/// (exclusively, mode `0600`), else the region of that name.
pub(crate) fn shm_open(name: &CStr, create: bool) -> io::Result<OwnedFd> {
    let flags: c_int = libc::O_RDWR | libc::O_CLOEXEC | if create { libc::O_CREAT | libc::O_EXCL } else { 0 };
    // SAFETY: `name` is NUL-terminated.
    let fd = unsafe { libc::shm_open(name.as_ptr(), flags, 0o600) };
    // SAFETY: `fd` is `shm_open`'s result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}

/// `shm_unlink(name)`.
pub(crate) fn shm_unlink(name: &CStr) -> io::Result<()> {
    // SAFETY: `name` is NUL-terminated.
    check(unsafe { libc::shm_unlink(name.as_ptr()) }).map(drop)
}
