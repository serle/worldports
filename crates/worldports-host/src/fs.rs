//! `Host`'s files: `std::fs` and the kernel's `*at` and descriptor calls.

use core::ffi::CStr;
use std::{
    fs::{self, FileType},
    io,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::fs::FileExt,
    },
    path::{Path, PathBuf},
    string::String,
    vec::Vec,
};

use crate::linux::fs::{self as sys, OfdCommand};
use worldports::{AsDescriptor, DirEntry, FallocateFlags, FileHandle, FileKind, FlockOp, Fs, Leak, Metadata, OfdLock, OpenOptions, StatFlags, StatFs, Statx, StatxMask, UnlinkFlags, XattrFlags};

/// [`Host`]'s files: `std::fs` and the kernel's calls.
///
/// [`Host`]: struct@crate::Host
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdFs;

/// A directory [`StdFs`] opened.
#[derive(Debug)]
pub struct StdDir(OwnedFd);
impl Leak for StdDir {}
impl AsFd for StdDir {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// Reads the directory at `path` (`std::fs::read_dir`) as a world's entries.
///
/// # Errors
/// As `std::fs::read_dir`.
#[doc(hidden)]
pub fn read_dir_of(path: &Path) -> io::Result<Vec<DirEntry>> {
    let mut out = Vec::new();
    for e in fs::read_dir(path)? {
        let e = e?;
        out.push(DirEntry::new(e.file_name(), kind_of(e.file_type()?)));
    }
    Ok(out)
}

/// Returns the filesystem statistics of the real path `path` (`statfs(2)`).
///
/// # Errors
/// As `statfs(2)`.
#[doc(hidden)]
pub fn statfs_of(path: &Path) -> io::Result<StatFs> {
    sys::statfs_path(path)
}

/// `name` under the directory `dir` as the kernel resolves it (`/proc/self/fd/<n>/<name>`; an
/// absolute `name` is itself, as `openat` reads it).
fn at(dir: &impl AsFd, name: &Path) -> PathBuf {
    sys::fd_path(dir.as_fd()).join(name)
}

impl Fs for StdFs {
    type File = fs::File;
    type Dir = StdDir;
    #[inline]
    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<fs::File> {
        fs::OpenOptions::from(opts).open(path)
    }
    #[inline]
    fn read_at(&self, file: &fs::File, buf: &mut [u8], at: u64) -> io::Result<usize> {
        file.read_at(buf, at)
    }
    #[inline]
    fn write_at(&self, file: &fs::File, bytes: &[u8], at: u64) -> io::Result<usize> {
        file.write_at(bytes, at)
    }
    #[inline]
    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        fs::read(path)
    }
    #[inline]
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        fs::read_to_string(path)
    }
    #[inline]
    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        fs::write(path, bytes)
    }
    #[inline]
    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
        read_dir_of(path.as_ref())
    }
    #[inline]
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        fs::metadata(path).map(|m| Metadata::from(&m))
    }
    #[inline]
    fn statfs(&self, path: impl AsRef<Path>) -> io::Result<StatFs> {
        statfs_of(path.as_ref())
    }
    #[inline]
    fn sync_all(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        sys::sync(file.as_descriptor().fd()?, false)
    }
    #[inline]
    fn sync_data(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        sys::sync(file.as_descriptor().fd()?, true)
    }
    #[inline]
    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::create_dir_all(path)
    }
    #[inline]
    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::remove_file(path)
    }
    #[inline]
    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        fs::rename(from, to)
    }
    #[inline]
    fn real_path(&self, path: impl AsRef<Path>) -> Option<PathBuf> {
        Some(path.as_ref().to_path_buf())
    }
    #[inline]
    fn read_link(&self, path: impl AsRef<Path>) -> io::Result<PathBuf> {
        fs::read_link(path)
    }
    #[inline]
    fn symlink_metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        fs::symlink_metadata(path).map(|m| Metadata::from(&m))
    }
    #[inline]
    fn hard_link(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        fs::hard_link(from, to)
    }
    #[inline]
    fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::remove_dir(path)
    }
    #[inline]
    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<StdDir> {
        sys::open_dir(path.as_ref()).map(StdDir)
    }
    #[inline]
    fn open_at(&self, dir: &StdDir, name: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<fs::File> {
        fs::OpenOptions::from(opts).open(at(dir, name.as_ref()))
    }
    #[inline]
    fn link_at(&self, from: &impl AsDescriptor<Self>, dir: &StdDir, name: impl AsRef<Path>) -> io::Result<()> {
        sys::link_fd(from.as_descriptor().fd()?, &at(dir, name.as_ref()))
    }
    #[inline]
    fn unlink_at(&self, dir: &StdDir, name: impl AsRef<Path>, flags: UnlinkFlags) -> io::Result<()> {
        sys::unlink_at(dir.as_fd(), name.as_ref(), flags.bits())
    }
    #[inline]
    fn stat_at(&self, dir: &StdDir, name: impl AsRef<Path>, flags: StatFlags) -> io::Result<Metadata> {
        sys::stat_at(dir.as_fd(), name.as_ref(), flags.bits())
    }
    #[inline]
    fn fstat(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Metadata> {
        sys::fstat(fd.as_descriptor().fd()?)
    }
    #[inline]
    fn fstatfs(&self, fd: &impl AsDescriptor<Self>) -> io::Result<StatFs> {
        sys::fstatfs(fd.as_descriptor().fd()?)
    }
    #[inline]
    fn statx(&self, fd: &impl AsDescriptor<Self>, mask: StatxMask) -> io::Result<Statx> {
        sys::statx(fd.as_descriptor().fd()?, mask)
    }
    #[inline]
    fn set_len(&self, fd: &impl AsDescriptor<Self>, len: u64) -> io::Result<()> {
        sys::set_len(fd.as_descriptor().fd()?, len)
    }
    #[inline]
    fn fallocate(&self, fd: &impl AsDescriptor<Self>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
        sys::fallocate(fd.as_descriptor().fd()?, mode.bits(), at, len)
    }
    #[inline]
    fn xattr_get(&self, fd: &impl AsDescriptor<Self>, name: &CStr, buf: &mut [u8]) -> io::Result<usize> {
        sys::xattr_get(fd.as_descriptor().fd()?, name, buf)
    }
    #[inline]
    fn xattr_set(&self, fd: &impl AsDescriptor<Self>, name: &CStr, value: &[u8], flags: XattrFlags) -> io::Result<()> {
        sys::xattr_set(fd.as_descriptor().fd()?, name, value, flags.bits())
    }
    #[inline]
    fn flock(&self, fd: &impl AsDescriptor<Self>, op: FlockOp) -> io::Result<()> {
        sys::flock(fd.as_descriptor().fd()?, op.bits())
    }
    #[inline]
    fn ofd_lock(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<()> {
        sys::ofd(fd.as_descriptor().fd()?, OfdCommand::Set, lock).map(drop)
    }
    #[inline]
    fn ofd_query(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<OfdLock> {
        sys::ofd(fd.as_descriptor().fd()?, OfdCommand::Get, lock)
    }
    #[inline]
    fn open_by_handle_at(&self, mount: &impl AsDescriptor<Self>, handle: &FileHandle, opts: &OpenOptions) -> io::Result<fs::File> {
        sys::open_by_handle_file(mount.as_descriptor().fd()?, handle, &fs::OpenOptions::from(opts))
    }
}

fn kind_of(t: FileType) -> FileKind {
    if t.is_symlink() {
        FileKind::Symlink
    } else if t.is_dir() {
        FileKind::Dir
    } else if t.is_file() {
        FileKind::File
    } else {
        FileKind::Other
    }
}
