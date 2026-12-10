//! The storage calls `StdFs` makes through its kernel: positional I/O, `renameat2`, the inode
//! and encryption `ioctl` reads, `futimens` and `sync_file_range`.

use core::ffi::{c_int, c_long};
use std::{
    io::{self, IoSlice, IoSliceMut},
    os::fd::{AsRawFd, BorrowedFd},
    path::Path,
};

use worldports::{EncryptionKey, EncryptionPolicy, FileTime, FileTimes, KeyStatus};

use super::fs::c_path;

/// `FS_IOC_GET_ENCRYPTION_POLICY_EX`: `_IOWR('f', 22, __u8[9])`.
const GET_ENCRYPTION_POLICY_EX: libc::Ioctl = 0xC009_6616;
/// `FS_IOC_GET_ENCRYPTION_KEY_STATUS`: `_IOWR('f', 26, struct fscrypt_get_key_status_arg)`.
const GET_ENCRYPTION_KEY_STATUS: libc::Ioctl = 0xC080_661A;

/// An offset the kernel takes as `off_t`; one past `i64::MAX` is `EINVAL`, as the kernel answers.
fn offset(at: u64) -> io::Result<libc::off_t> {
    libc::off_t::try_from(at).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// A buffer count the kernel takes as `int`.
fn count(n: usize) -> io::Result<c_int> {
    c_int::try_from(n).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// A byte count from a call's `ssize_t`, or the thread's `errno`.
fn bytes(n: isize) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// A call's `-1` as the thread's `errno`.
fn check(r: c_int) -> io::Result<()> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// `pread(2)`: the bytes read.
pub(crate) fn pread(fd: BorrowedFd<'_>, buf: &mut [u8], at: u64) -> io::Result<usize> {
    let at = offset(at)?;
    // SAFETY: `buf` is live and writable for its length, and the kernel writes at most that much.
    bytes(unsafe { libc::pread(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), at) })
}

/// `pwrite(2)`: the bytes written.
pub(crate) fn pwrite(fd: BorrowedFd<'_>, buf: &[u8], at: u64) -> io::Result<usize> {
    let at = offset(at)?;
    // SAFETY: `buf` is live and readable for its length.
    bytes(unsafe { libc::pwrite(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len(), at) })
}

/// `preadv2(2)` with the `RWF_*` flags, at `at` or (`None`) the file's position: the bytes read.
pub(crate) fn preadv2(fd: BorrowedFd<'_>, bufs: &mut [IoSliceMut<'_>], at: Option<u64>, flags: c_int) -> io::Result<usize> {
    let (at, n) = (at.map_or(Ok(-1), offset)?, count(bufs.len())?);
    // SAFETY: `IoSliceMut` is ABI-compatible with `iovec` on Unix; each names a live, writable
    // buffer for its length, and the kernel writes within them.
    bytes(unsafe { libc::preadv2(fd.as_raw_fd(), bufs.as_mut_ptr().cast(), n, at, flags) })
}

/// `pwritev2(2)` with the `RWF_*` flags, at `at` or (`None`) the file's position: the bytes
/// written.
pub(crate) fn pwritev2(fd: BorrowedFd<'_>, bufs: &[IoSlice<'_>], at: Option<u64>, flags: c_int) -> io::Result<usize> {
    let (at, n) = (at.map_or(Ok(-1), offset)?, count(bufs.len())?);
    // SAFETY: `IoSlice` is ABI-compatible with `iovec` on Unix; each names a live buffer the
    // kernel only reads.
    bytes(unsafe { libc::pwritev2(fd.as_raw_fd(), bufs.as_ptr().cast(), n, at, flags) })
}

/// `renameat2(2)`.
pub(crate) fn renameat2(from_dir: BorrowedFd<'_>, from: &Path, to_dir: BorrowedFd<'_>, to: &Path, flags: u32) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both descriptors are open; both paths are NUL-terminated and only read.
    check(unsafe { libc::renameat2(from_dir.as_raw_fd(), from.as_ptr(), to_dir.as_raw_fd(), to.as_ptr(), flags) })
}

/// `ioctl(FS_IOC_GETFLAGS)`: the inode flags.
pub(crate) fn get_flags(fd: BorrowedFd<'_>) -> io::Result<u32> {
    // The request's encoded size is a `long`; file systems write an `int` into it, but a `long`
    // of room is what the number promises.
    let mut flags: c_long = 0;
    // SAFETY: `fd` is open; the kernel writes at most one `long` through the pointer, which is
    // live.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), libc::FS_IOC_GETFLAGS, &raw mut flags) })?;
    Ok(u32::try_from(flags & 0xffff_ffff).expect("invariant: masked to 32 bits"))
}

/// `fscrypt_get_policy_ex_arg`, with room for the larger (version 2) policy.
#[repr(C)]
struct PolicyArg {
    size: u64,
    policy: [u8; 24],
}

/// `ioctl(FS_IOC_GET_ENCRYPTION_POLICY_EX)`: `None` when the file is not encrypted (`ENODATA`).
pub(crate) fn encryption_policy(fd: BorrowedFd<'_>) -> io::Result<Option<EncryptionPolicy>> {
    let mut arg = PolicyArg { size: 24, policy: [0; 24] };
    // SAFETY: `fd` is open; `arg` is a live `fscrypt_get_policy_ex_arg` whose `size` is the room
    // in `policy`, which bounds what the kernel writes.
    match check(unsafe { libc::ioctl(fd.as_raw_fd(), GET_ENCRYPTION_POLICY_EX, &raw mut arg) }) {
        Err(e) if e.raw_os_error() == Some(libc::ENODATA) => return Ok(None),
        answer => answer?,
    }
    let p = &arg.policy;
    let key = match p[0] {
        0 => {
            let mut d = [0; 8];
            d.copy_from_slice(&p[4..12]);
            EncryptionKey::Descriptor(d)
        }
        2 => {
            let mut id = [0; 16];
            id.copy_from_slice(&p[8..24]);
            EncryptionKey::Identifier(id)
        }
        v => return Err(io::Error::new(io::ErrorKind::Unsupported, UnknownPolicyVersion(v))),
    };
    Ok(Some(EncryptionPolicy {
        contents_mode: p[1],
        filenames_mode: p[2],
        flags: p[3],
        key,
    }))
}

/// An encryption policy of a version this crate does not read.
#[derive(Debug, thiserror::Error)]
#[error("encryption policy version {0} is not one this crate reads")]
pub(crate) struct UnknownPolicyVersion(u8);

/// `fscrypt_get_key_status_arg`.
#[repr(C)]
struct KeyStatusArg {
    spec_type: u32,
    spec_reserved: u32,
    spec: [u8; 32],
    reserved: [u32; 6],
    status: u32,
    status_flags: u32,
    user_count: u32,
    out_reserved: [u32; 13],
}

const _: () = assert!(size_of::<KeyStatusArg>() == 128, "the kernel's `fscrypt_get_key_status_arg` is 128 bytes");

/// `ioctl(FS_IOC_GET_ENCRYPTION_KEY_STATUS)` of the key `key` names.
pub(crate) fn key_status(fd: BorrowedFd<'_>, key: &EncryptionKey) -> io::Result<KeyStatus> {
    let mut arg = KeyStatusArg {
        spec_type: 0,
        spec_reserved: 0,
        spec: [0; 32],
        reserved: [0; 6],
        status: 0,
        status_flags: 0,
        user_count: 0,
        out_reserved: [0; 13],
    };
    match key {
        EncryptionKey::Descriptor(d) => {
            arg.spec_type = 1;
            arg.spec[..8].copy_from_slice(d);
        }
        EncryptionKey::Identifier(id) => {
            arg.spec_type = 2;
            arg.spec[..16].copy_from_slice(id);
        }
    }
    // SAFETY: `fd` is open; `arg` is a live `fscrypt_get_key_status_arg`, which the kernel reads
    // and writes within its 128 bytes.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), GET_ENCRYPTION_KEY_STATUS, &raw mut arg) })?;
    match arg.status {
        1 => Ok(KeyStatus::Absent),
        2 => Ok(KeyStatus::Present {
            added_by_self: arg.status_flags & 1 != 0,
            users: arg.user_count,
        }),
        3 => Ok(KeyStatus::IncompletelyRemoved),
        _ => Err(io::Error::from_raw_os_error(libc::EPROTO)),
    }
}

/// A `FileTime` as `futimens`' `timespec`.
fn timespec(t: FileTime) -> libc::timespec {
    const NANOS: i64 = 1_000_000_000;
    match t {
        FileTime::Now => libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_NOW },
        FileTime::Omit => libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT },
        FileTime::At(w) => {
            let n = w.as_unix_nanos();
            libc::timespec {
                tv_sec: n.div_euclid(NANOS),
                tv_nsec: n.rem_euclid(NANOS),
            }
        }
    }
}

/// `utimensat(2)` of the descriptor itself (`futimens`).
pub(crate) fn futimens(fd: BorrowedFd<'_>, times: FileTimes) -> io::Result<()> {
    let ts = [timespec(times.accessed), timespec(times.modified)];
    // SAFETY: `fd` is open; `ts` is two live `timespec`s, which the kernel only reads.
    check(unsafe { libc::futimens(fd.as_raw_fd(), ts.as_ptr()) })
}

/// `sync_file_range(2)`.
pub(crate) fn sync_file_range(fd: BorrowedFd<'_>, at: u64, len: u64, flags: u32) -> io::Result<()> {
    let (at, len) = (offset(at)?, offset(len)?);
    // SAFETY: `fd` is open; the call takes no pointer.
    check(unsafe { libc::sync_file_range(fd.as_raw_fd(), at, len, flags) })
}
