//! The kernel calls `StdFs` makes, one function each.

use core::{
    ffi::{CStr, c_int},
    mem::{self, MaybeUninit},
};
use std::{
    ffi::{CString, OsString},
    format,
    fs::{self, OpenOptions},
    io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
    vec,
    vec::Vec,
};

use worldports::{FileHandle, FileId, FileKind, LockKind, Metadata, OfdLock, StatFs, Statx, StatxAttributes, StatxMask, WallTime};

/// `path` as a C string.
pub(crate) fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// A call's `-1` as the thread's `errno`.
fn check(r: c_int) -> io::Result<c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

/// The path through which the kernel resolves descriptor `fd` (`/proc/self/fd/<n>`).
pub(crate) fn fd_path(fd: BorrowedFd<'_>) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

/// A file kind from `st_mode`.
pub(crate) fn kind_of_mode(mode: u32) -> FileKind {
    match mode & libc::S_IFMT {
        libc::S_IFREG => FileKind::File,
        libc::S_IFDIR => FileKind::Dir,
        libc::S_IFLNK => FileKind::Symlink,
        _ => FileKind::Other,
    }
}

fn metadata_of_stat(s: &libc::stat) -> Metadata {
    Metadata::new(u64::try_from(s.st_size).unwrap_or(0), kind_of_mode(s.st_mode), FileId::new(s.st_dev, s.st_ino))
}

/// `open` on a directory: `O_RDONLY | O_DIRECTORY | O_CLOEXEC`.
pub(crate) fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    openat(None, path, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
}

/// `openat(dir, path, flags, mode)`, `dir` `None` being the working directory.
pub(crate) fn openat(dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int, mode: u32) -> io::Result<OwnedFd> {
    let c = c_path(path)?;
    let dir = dir.map_or(libc::AT_FDCWD, |d| d.as_raw_fd());
    // SAFETY: `dir` is open or `AT_FDCWD`; `c` is NUL-terminated; the mode is an integer the call
    // reads only with `O_CREAT` or `O_TMPFILE`; the descriptor returned is new and owned here.
    let fd = check(unsafe { libc::openat(dir, c.as_ptr(), flags, mode) })?;
    // SAFETY: `fd` is a fresh descriptor no one else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `readlinkat(2)` of `path` under `dir` (`None`: the working directory): the link's target.
pub(crate) fn readlinkat(dir: Option<BorrowedFd<'_>>, path: &Path) -> io::Result<PathBuf> {
    let c = c_path(path)?;
    let dir = dir.map_or(libc::AT_FDCWD, |d| d.as_raw_fd());
    let mut room = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `dir` is open or `AT_FDCWD`; `c` is NUL-terminated; `room` is writable for its
    // length, which the call never writes past.
    let n = unsafe { libc::readlinkat(dir, c.as_ptr(), room.as_mut_ptr().cast(), room.len()) };
    let n = usize::try_from(n).map_err(|_| io::Error::last_os_error())?;
    // A target that fills the room may have been cut: `readlink` says nothing of it.
    if n == room.len() {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    room.truncate(n);
    Ok(PathBuf::from(OsString::from_vec(room)))
}

/// `linkat(AT_FDCWD, "/proc/self/fd/<from>", AT_FDCWD, to, AT_SYMLINK_FOLLOW)`: name the open
/// file `from` (an `O_TMPFILE` file) at `to`, the unprivileged form.
pub(crate) fn link_fd(from: BorrowedFd<'_>, dir: BorrowedFd<'_>, name: &Path) -> io::Result<()> {
    let c = c_path(name)?;
    // SAFETY: both descriptors are open; the empty path and `c` are NUL-terminated and only read.
    check(unsafe { libc::linkat(from.as_raw_fd(), c"".as_ptr(), dir.as_raw_fd(), c.as_ptr(), libc::AT_EMPTY_PATH) }).map(drop)
}

/// `unlinkat(dir, name, flags)`.
pub(crate) fn unlink_at(dir: BorrowedFd<'_>, name: &Path, flags: i32) -> io::Result<()> {
    let c = c_path(name)?;
    // SAFETY: `dir` is open; `c` is NUL-terminated.
    check(unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), flags) }).map(drop)
}

/// `fstatat(dir, name, flags)`.
pub(crate) fn stat_at(dir: BorrowedFd<'_>, name: &Path, flags: i32) -> io::Result<Metadata> {
    let c = c_path(name)?;
    let mut s = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir` is open; `c` is NUL-terminated; `s` is a writable `stat` the call fills.
    check(unsafe { libc::fstatat(dir.as_raw_fd(), c.as_ptr(), s.as_mut_ptr(), flags) })?;
    // SAFETY: the call returned 0, so it filled `s`.
    Ok(metadata_of_stat(&unsafe { s.assume_init() }))
}

/// `fstat(fd)`.
pub(crate) fn fstat(fd: BorrowedFd<'_>) -> io::Result<Metadata> {
    let mut s = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `fd` is open; `s` is a writable `stat` the call fills.
    check(unsafe { libc::fstat(fd.as_raw_fd(), s.as_mut_ptr()) })?;
    // SAFETY: the call returned 0, so it filled `s`.
    Ok(metadata_of_stat(&unsafe { s.assume_init() }))
}

/// `fstatfs(fd)`.
pub(crate) fn fstatfs(fd: BorrowedFd<'_>) -> io::Result<StatFs> {
    let mut s = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `fd` is open; `s` is a writable `statfs` the call fills.
    check(unsafe { libc::fstatfs(fd.as_raw_fd(), s.as_mut_ptr()) })?;
    // SAFETY: the call returned 0, so it filled `s`.
    Ok(statfs_from(&unsafe { s.assume_init() }))
}

/// A kernel `statfs` as a world's [`StatFs`].
pub(crate) fn statfs_from(s: &libc::statfs) -> StatFs {
    #[expect(clippy::cast_sign_loss, reason = "f_type is a magic number; f_bsize is positive")]
    StatFs {
        fs_type: s.f_type as u64,
        block_size: s.f_bsize as u64,
        blocks: s.f_blocks,
        blocks_free: s.f_bfree,
    }
}

/// `statx(fd, "", AT_EMPTY_PATH, mask)`.
pub(crate) fn statx(fd: BorrowedFd<'_>, mask: StatxMask) -> io::Result<Statx> {
    let mut s = MaybeUninit::<libc::statx>::uninit();
    // SAFETY: `fd` is open; the empty path is NUL-terminated; `s` is a writable `statx`.
    check(unsafe { libc::statx(fd.as_raw_fd(), c"".as_ptr(), libc::AT_EMPTY_PATH, mask.bits(), s.as_mut_ptr()) })?;
    // SAFETY: the call returned 0, so it filled `s`.
    let s = unsafe { s.assume_init() };
    let mut mask = StatxMask::from_bits_retain(s.stx_mask);
    let mut time = |t: libc::statx_timestamp, bit: StatxMask| {
        let at = t.tv_sec.checked_mul(1_000_000_000).and_then(|n| n.checked_add(i64::from(t.tv_nsec)));
        if at.is_none() {
            mask = StatxMask::from_bits_retain(mask.bits() & !bit.bits());
        }
        at.map_or(WallTime::EPOCH, WallTime::from_unix_nanos)
    };
    let (atime, mtime, ctime, btime) = (
        time(s.stx_atime, StatxMask::ATIME),
        time(s.stx_mtime, StatxMask::MTIME),
        time(s.stx_ctime, StatxMask::CTIME),
        time(s.stx_btime, StatxMask::BTIME),
    );
    Ok(Statx {
        mask,
        mode: s.stx_mode,
        nlink: s.stx_nlink,
        ino: s.stx_ino,
        size: s.stx_size,
        blocks: s.stx_blocks,
        blksize: s.stx_blksize,
        dev: (s.stx_dev_major, s.stx_dev_minor),
        rdev: (s.stx_rdev_major, s.stx_rdev_minor),
        mnt_id: s.stx_mnt_id,
        attributes: StatxAttributes::from_bits_retain(s.stx_attributes),
        attributes_mask: StatxAttributes::from_bits_retain(s.stx_attributes_mask),
        atime,
        mtime,
        ctime,
        btime,
        dio_mem_align: s.stx_dio_mem_align,
        dio_offset_align: s.stx_dio_offset_align,
        dio_read_offset_align: s.stx_dio_read_offset_align,
        atomic_write_unit_min: s.stx_atomic_write_unit_min,
        atomic_write_unit_max: s.stx_atomic_write_unit_max,
        atomic_write_unit_max_opt: s.stx_atomic_write_unit_max_opt,
        atomic_write_segments_max: s.stx_atomic_write_segments_max,
    })
}

/// `fallocate(fd, mode, at, len)`.
pub(crate) fn fallocate(fd: BorrowedFd<'_>, mode: i32, at: u64, len: u64) -> io::Result<()> {
    let off = |v: u64| libc::off_t::try_from(v).map_err(|_| io::Error::from_raw_os_error(libc::EFBIG));
    // SAFETY: `fd` is open.
    check(unsafe { libc::fallocate(fd.as_raw_fd(), mode, off(at)?, off(len)?) }).map(drop)
}

/// `fgetxattr(fd, name, buf)`: the attribute's length.
pub(crate) fn xattr_get(fd: BorrowedFd<'_>, name: &CStr, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `fd` is open; `name` is NUL-terminated; `buf` is writable for its length.
    let r = unsafe { libc::fgetxattr(fd.as_raw_fd(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    usize::try_from(r).map_err(|_| io::Error::last_os_error())
}

/// `fsetxattr(fd, name, value, flags)`.
pub(crate) fn xattr_set(fd: BorrowedFd<'_>, name: &CStr, value: &[u8], flags: i32) -> io::Result<()> {
    // SAFETY: `fd` is open; `name` is NUL-terminated; `value` is readable for its length.
    check(unsafe { libc::fsetxattr(fd.as_raw_fd(), name.as_ptr(), value.as_ptr().cast(), value.len(), flags) }).map(drop)
}

/// `flock(fd, op)`.
pub(crate) fn flock(fd: BorrowedFd<'_>, op: i32) -> io::Result<()> {
    // SAFETY: `fd` is open.
    check(unsafe { libc::flock(fd.as_raw_fd(), op) }).map(drop)
}

/// The `fcntl(2)` open-file-description lock commands
/// [`Linux::fcntl_ofd`](crate::Linux::fcntl_ofd) makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OfdCommand {
    /// Takes or releases the lock, refusing at once when another holder conflicts
    /// (`F_OFD_SETLK`).
    Set,
    /// Asks which lock would conflict, without taking one (`F_OFD_GETLK`).
    Get,
}

impl OfdCommand {
    /// Returns the command's `fcntl` number.
    const fn raw(self) -> c_int {
        match self {
            Self::Set => libc::F_OFD_SETLK,
            Self::Get => libc::F_OFD_GETLK,
        }
    }
}

/// Makes the OFD lock call `cmd` with `lock` on `fd` (`fcntl(2)`), and returns the kernel's
/// answer read back: for [`OfdCommand::Get`], the conflicting lock, or `Unlocked` when none.
pub(crate) fn ofd(fd: BorrowedFd<'_>, cmd: OfdCommand, lock: &OfdLock) -> io::Result<OfdLock> {
    let kind = match lock.kind {
        LockKind::Read => libc::F_RDLCK,
        LockKind::Write => libc::F_WRLCK,
        LockKind::Unlocked => libc::F_UNLCK,
        _ => return Err(io::Error::from_raw_os_error(libc::EINVAL)),
    };
    let off = |v: u64| libc::off_t::try_from(v).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL));
    // SAFETY: `flock` is plain old data; every field the call reads is set below.
    let mut l: libc::flock = unsafe { mem::zeroed() };
    l.l_type = i16::try_from(kind).unwrap_or(0);
    l.l_whence = i16::try_from(libc::SEEK_SET).unwrap_or(0);
    l.l_start = off(lock.start)?;
    l.l_len = off(lock.len)?;
    // SAFETY: `fd` is open; `l` is a live `flock` (OFD locks require `l_pid` 0, as zeroed).
    check(unsafe { libc::fcntl(fd.as_raw_fd(), cmd.raw(), &raw mut l) })?;
    let kind = match i32::from(l.l_type) {
        libc::F_RDLCK => LockKind::Read,
        libc::F_WRLCK => LockKind::Write,
        _ => LockKind::Unlocked,
    };
    Ok(OfdLock {
        kind,
        start: u64::try_from(l.l_start).unwrap_or(0),
        len: u64::try_from(l.l_len).unwrap_or(0),
    })
}

/// `name_to_handle_at(dir, path, flags)`: the file's handle and the id of its mount.
pub(crate) fn name_to_handle_at(dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int) -> io::Result<(FileHandle, i32)> {
    let c = c_path(path)?;
    let size = libc::MAX_HANDLE_SZ.unsigned_abs();
    let room = usize::try_from(size).unwrap_or(0);
    let head = size_of::<libc::c_uint>() + size_of::<c_int>();
    // A `struct file_handle` with room for the largest handle, in words so its header is aligned.
    let mut buf = vec![0u32; (head + room).div_ceil(4)];
    buf[0] = size;
    let raw: *mut libc::file_handle = buf.as_mut_ptr().cast();
    let mut mount = 0;
    let at = dir.map_or(libc::AT_FDCWD, |d| d.as_raw_fd());
    // SAFETY: `c` is NUL-terminated; `raw` points at a `file_handle` whose `handle_bytes` says the
    // room after its header, which `buf` holds; `mount` is writable.
    check(unsafe { libc::name_to_handle_at(at, c.as_ptr(), raw.cast(), &raw mut mount, flags) })?;
    let n = usize::try_from(buf[0]).map_or(room, |n| n.min(room));
    let handle_type = c_int::from_ne_bytes(buf[1].to_ne_bytes());
    let bytes: Vec<u8> = buf[2..].iter().flat_map(|w| w.to_ne_bytes()).take(n).collect();
    Ok((FileHandle::new(handle_type, bytes), mount))
}

/// `open_by_handle_at(mount, handle, flags)`: a new descriptor of the file.
pub(crate) fn open_by_handle_with(mount: BorrowedFd<'_>, handle: &FileHandle, flags: c_int) -> io::Result<OwnedFd> {
    let n = handle.as_bytes().len();
    let head = size_of::<libc::c_uint>() + size_of::<c_int>();
    // A `struct file_handle`: its two header words, then the handle's bytes, in a buffer of
    // words so it is aligned for the header.
    let mut bytes = Vec::with_capacity(head + n);
    bytes.extend_from_slice(&libc::c_uint::try_from(n).unwrap_or(0).to_ne_bytes());
    bytes.extend_from_slice(&handle.handle_type().to_ne_bytes());
    bytes.extend_from_slice(handle.as_bytes());
    bytes.resize((head + n).div_ceil(4) * 4, 0);
    let mut buf: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|w| u32::from_ne_bytes(*w)).collect();
    let raw: *mut libc::file_handle = buf.as_mut_ptr().cast();
    // SAFETY: `mount` is open; `raw` is a valid `file_handle` of `n` bytes.
    let fd = check(unsafe { libc::open_by_handle_at(mount.as_raw_fd(), raw.cast(), flags) })?;
    // SAFETY: `fd` is a fresh descriptor no one else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `open_by_handle_at(2)` of `handle` under `mount` (`O_PATH`): a path-only descriptor of the
/// file, which the caller reopens through `/proc/self/fd/<n>` with the open options it was given.
pub(crate) fn open_by_handle(mount: BorrowedFd<'_>, handle: &FileHandle) -> io::Result<OwnedFd> {
    open_by_handle_with(mount, handle, libc::O_PATH | libc::O_CLOEXEC)
}

/// `open_by_handle_at(2)` of `handle` under `mount`, opened as `opts` say: as a path, reopened with
/// `opts`; or, where the filesystem refuses an `O_PATH` open (pidfs, under `FD_PIDFS_ROOT`, whose
/// descriptors also refuse a reopen), opened as that filesystem opens its files, which is the one
/// way it opens them (a pidfd is read-write whatever is asked).
pub(crate) fn open_by_handle_file(mount: BorrowedFd<'_>, handle: &FileHandle, opts: &OpenOptions) -> io::Result<fs::File> {
    match open_by_handle(mount, handle) {
        Ok(path) => opts.open(fd_path(path.as_fd())),
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => open_by_handle_with(mount, handle, libc::O_RDONLY | libc::O_CLOEXEC).map(fs::File::from),
        Err(e) => Err(e),
    }
}

/// `fsync(fd)`, or `fdatasync(fd)` when `data_only`.
pub(crate) fn sync(fd: BorrowedFd<'_>, data_only: bool) -> io::Result<()> {
    let r = if data_only {
        // SAFETY: `fd` is open.
        unsafe { libc::fdatasync(fd.as_raw_fd()) }
    } else {
        // SAFETY: `fd` is open.
        unsafe { libc::fsync(fd.as_raw_fd()) }
    };
    check(r).map(drop)
}

/// The kernel's `statfs` of a path.
pub(crate) fn statfs_path(path: &Path) -> io::Result<StatFs> {
    let c = c_path(path)?;
    let mut s = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `c` is a NUL-terminated path; `s` is a writable `statfs` the call fills.
    check(unsafe { libc::statfs(c.as_ptr(), s.as_mut_ptr()) })?;
    // SAFETY: the call returned 0, so it filled `s`.
    Ok(statfs_from(&unsafe { s.assume_init() }))
}
