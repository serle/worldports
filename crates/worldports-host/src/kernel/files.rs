//! The file calls of `Linux`: system calls no typed part of `Host` makes (its files are
//! `std::fs`'s), kept as a library of typed calls for a world that models files itself.

use core::ffi::{CStr, c_int};
use std::{
    io,
    os::fd::{BorrowedFd, OwnedFd},
    path::Path,
};

use worldports::{FileHandle, FlockOp, Metadata, OfdLock, StatFlags, StatFs, UnlinkFlags, XattrFlags};

use super::Linux;
use crate::linux::fs::{self as raw_fs, OfdCommand};

#[expect(clippy::missing_errors_doc, reason = "each call's errors are the Linux call's, as for `Kernel`")]
impl Linux {
    /// `fstatat(2)` of `name` under `dir`.
    #[inline]
    #[track_caller]
    pub fn fstatat(self, dir: BorrowedFd<'_>, name: &Path, flags: StatFlags) -> io::Result<Metadata> {
        raw_fs::stat_at(dir, name, flags.bits())
    }
    /// `statfs(2)` of a path.
    #[inline]
    #[track_caller]
    pub fn statfs(self, path: &Path) -> io::Result<StatFs> {
        raw_fs::statfs_path(path)
    }
    /// `linkat(2)` naming the open file `from` as `name` under `dir`, by its descriptor
    /// (`AT_EMPTY_PATH`, which needs no capability).
    #[inline]
    #[track_caller]
    pub fn linkat(self, from: BorrowedFd<'_>, dir: BorrowedFd<'_>, name: &Path) -> io::Result<()> {
        raw_fs::link_fd(from, dir, name)
    }
    /// `unlinkat(2)` of `name` under `dir`.
    #[inline]
    #[track_caller]
    pub fn unlinkat(self, dir: BorrowedFd<'_>, name: &Path, flags: UnlinkFlags) -> io::Result<()> {
        raw_fs::unlink_at(dir, name, flags.bits())
    }
    /// `fgetxattr(2)`: the attribute's length.
    #[inline]
    #[track_caller]
    pub fn fgetxattr(self, fd: BorrowedFd<'_>, name: &CStr, buf: &mut [u8]) -> io::Result<usize> {
        raw_fs::xattr_get(fd, name, buf)
    }
    /// `fsetxattr(2)`.
    #[inline]
    #[track_caller]
    pub fn fsetxattr(self, fd: BorrowedFd<'_>, name: &CStr, value: &[u8], flags: XattrFlags) -> io::Result<()> {
        raw_fs::xattr_set(fd, name, value, flags.bits())
    }
    /// `flock(2)`.
    #[inline]
    #[track_caller]
    pub fn flock(self, fd: BorrowedFd<'_>, op: FlockOp) -> io::Result<()> {
        raw_fs::flock(fd, op.bits())
    }
    /// `fcntl(2)` with an open-file-description lock command: the kernel's answer read back.
    #[inline]
    #[track_caller]
    pub fn fcntl_ofd(self, fd: BorrowedFd<'_>, command: OfdCommand, lock: &OfdLock) -> io::Result<OfdLock> {
        raw_fs::ofd(fd, command, lock)
    }
    /// `name_to_handle_at(2)` of `path` under `dir` (the working directory when `None`) with the
    /// `AT_*` flags: the file's handle and the id of its mount.
    #[inline]
    #[track_caller]
    pub fn name_to_handle_at(self, dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int) -> io::Result<(FileHandle, i32)> {
        raw_fs::name_to_handle_at(dir, path, flags)
    }
    /// `open_by_handle_at(2)` of `handle` under `mount` with the `O_*` flags.
    #[inline]
    #[track_caller]
    pub fn open_by_handle_at(self, mount: BorrowedFd<'_>, handle: &FileHandle, flags: c_int) -> io::Result<OwnedFd> {
        raw_fs::open_by_handle_with(mount, handle, flags)
    }
    /// `fsync(2)`.
    #[inline]
    #[track_caller]
    pub fn fsync(self, fd: BorrowedFd<'_>) -> io::Result<()> {
        raw_fs::sync(fd, false)
    }
    /// `fdatasync(2)`.
    #[inline]
    #[track_caller]
    pub fn fdatasync(self, fd: BorrowedFd<'_>) -> io::Result<()> {
        raw_fs::sync(fd, true)
    }
}
