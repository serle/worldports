//! `Host`'s files: `std::fs` and the kernel's `*at` and descriptor calls.

use core::{
    ffi::CStr,
    fmt::{self, Formatter},
    ptr,
};
use std::{
    fs::{self, FileType},
    io::{self, IoSlice, IoSliceMut},
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    path::{Path, PathBuf},
    string::String,
    vec::Vec,
};

use crate::{
    Kernel, Linux, RawCall, TypedCall,
    kernel::{self, refused},
    linux::fs::{self as sys, OfdCommand},
};
use worldports::{
    AsDescriptor, Call, DirEntry, EncryptionPolicy, FallocateFlags, FileFlags, FileHandle, FileKind, FileTimes, FlockOp, Fs, KernelFeature, KeyStatus, Leak, Metadata, OfdLock, OpenOptions, Reach,
    RenameFlags, RwFlags, StatFlags, StatFs, Statx, StatxMask, SyncRangeFlags, UnlinkFlags, XattrFlags, fs_calls,
};

/// [`Host`]'s files: `std::fs`, and the storage calls through a [`Kernel`].
///
/// The whole-file and path calls are `std::fs`'s, each made only when the kernel admits
/// [`RawCall::StdFile`]. The storage calls (positional I/O, `statx`, `fstat`, `fstatfs`,
/// `fallocate`, `ftruncate`, `renameat2`, the `ioctl` reads, `futimens`, `fsync`, `fdatasync`,
/// `sync_file_range`) go through its kernel, each between the kernel's `enter` and `leave`, so a
/// kernel that faults a typed call (`fs.sync_data`) makes it answer the kernel's error.
/// Zero-sized over [`Linux`].
///
/// [`Host`]: struct@crate::Host
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct StdFs<K: Kernel = Linux> {
    kernel: K,
}

/// [`StdFs`](struct@StdFs) over [`Linux`], as a value: `fs: StdFs`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `fs: StdFs`")]
pub const StdFs: StdFs = StdFs { kernel: Linux };

const _: () = assert!(size_of::<StdFs>() == 0, "`StdFs` is zero-sized over Linux");

impl<K: Kernel> StdFs<K> {
    /// Returns the files over `kernel`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(kernel: K) -> Self {
        Self { kernel }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }

    /// Lends `kernel` as the files over it, for as long as the kernel lives.
    #[inline]
    pub(crate) const fn lend(kernel: &K) -> &Self {
        // SAFETY: `StdFs<K>` is `#[repr(transparent)]` over its one field, a `K`, so a valid,
        // aligned reference to a `K` is one to a `StdFs<K>`, for the same lifetime.
        unsafe { &*ptr::from_ref(kernel).cast::<Self>() }
    }

    /// Asks the kernel whether a call over `std::fs` may run: `Unsupported` when it may not.
    #[inline(always)]
    fn std_file(&self) -> io::Result<()> {
        if self.kernel.admits_real(RawCall::StdFile) { Ok(()) } else { Err(refused(RawCall::StdFile)) }
    }

    /// Makes the typed call `C` around `body`, between the kernel's `enter` and `leave`.
    #[inline]
    #[track_caller]
    fn typed<C: Call, T>(&self, detail: &dyn Fn(&mut Formatter<'_>) -> fmt::Result, body: impl FnOnce(&K) -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::new(C::ENTRY, detail);
        self.kernel.enter(&info)?;
        let answer = body(&self.kernel);
        self.kernel.leave(&info, answer.as_ref().map(drop));
        answer
    }
}

impl<K: Kernel> fmt::Debug for StdFs<K> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("StdFs")
    }
}

/// A directory [`StdFs`](struct@StdFs) opened.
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

impl<K: Kernel> Fs for StdFs<K> {
    type File = fs::File;
    type Dir = StdDir;
    #[inline]
    fn reach(&self) -> Reach {
        if K::REACH.is_simulated_by::<K>() {
            // SAFETY: `K` claims its own calls reach no device, and so refuses `StdFile` in
            // `admits_real`: every call of this part is then refused or goes through `K`.
            unsafe { Reach::simulated_by::<Self>() }
        } else {
            Reach::REAL
        }
    }
    #[inline]
    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<fs::File> {
        self.std_file()?;
        fs::OpenOptions::from(opts).open(path)
    }
    #[inline]
    #[track_caller]
    fn read_at(&self, file: &fs::File, buf: &mut [u8], at: u64) -> io::Result<usize> {
        let len = buf.len();
        self.typed::<fs_calls::ReadAt, _>(&|f| write!(f, "{len} bytes at {at}"), |k| k.pread(file.as_fd(), buf, at))
    }
    #[inline]
    #[track_caller]
    fn write_at(&self, file: &fs::File, bytes: &[u8], at: u64) -> io::Result<usize> {
        let len = bytes.len();
        self.typed::<fs_calls::WriteAt, _>(&|f| write!(f, "{len} bytes at {at}"), |k| k.pwrite(file.as_fd(), bytes, at))
    }
    #[inline]
    #[track_caller]
    fn read_at_with(&self, file: &fs::File, bufs: &mut [IoSliceMut<'_>], at: u64, flags: RwFlags) -> io::Result<Option<usize>> {
        let n = bufs.len();
        self.typed::<fs_calls::ReadAtWith, _>(&|f| write!(f, "{n} buffers at {at}, {flags:?}"), |k| {
            if !RwFlags::NOWAIT.contains(flags) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a read takes only `NOWAIT`"));
            }
            match k.preadv2(file.as_fd(), bufs, Some(at), flags) {
                Err(e) if flags.contains(RwFlags::NOWAIT) && e.kind() == io::ErrorKind::WouldBlock => Ok(None),
                answer => answer.map(Some),
            }
        })
    }
    #[inline]
    #[track_caller]
    fn write_at_with(&self, file: &fs::File, bufs: &[IoSlice<'_>], at: u64, flags: RwFlags) -> io::Result<usize> {
        let n = bufs.len();
        self.typed::<fs_calls::WriteAtWith, _>(&|f| write!(f, "{n} buffers at {at}, {flags:?}"), |k| {
            // `NOWAIT` would answer a write that must wait as an error, and `RWF_APPEND` would
            // write at the end, not at `at`.
            if !(RwFlags::DSYNC | RwFlags::ATOMIC).contains(flags) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a write takes only `DSYNC` and `ATOMIC`"));
            }
            if flags.contains(RwFlags::ATOMIC) {
                kernel::has(k, KernelFeature::AtomicWrite)?;
            }
            k.pwritev2(file.as_fd(), bufs, Some(at), flags)
        })
    }
    #[inline]
    #[track_caller]
    fn rename_at(&self, from_dir: &StdDir, from: impl AsRef<Path>, to_dir: &StdDir, to: impl AsRef<Path>, flags: RenameFlags) -> io::Result<()> {
        let (from, to) = (from.as_ref(), to.as_ref());
        self.typed::<fs_calls::RenameAt, _>(&|f| write!(f, "{} to {}, {flags:?}", from.display(), to.display()), |k| {
            k.renameat2(from_dir.as_fd(), from, to_dir.as_fd(), to, flags)
        })
    }
    #[inline]
    #[track_caller]
    fn file_flags(&self, fd: &impl AsDescriptor<Self>) -> io::Result<FileFlags> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::FileFlags, _>(&|f| f.write_str("FS_IOC_GETFLAGS"), |k| k.ioctl_getflags(fd))
    }
    #[inline]
    #[track_caller]
    fn encryption_policy(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Option<EncryptionPolicy>> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::EncryptionPolicy, _>(&|f| f.write_str("FS_IOC_GET_ENCRYPTION_POLICY_EX"), |k| k.ioctl_get_encryption_policy(fd))
    }
    #[inline]
    #[track_caller]
    fn encryption_key_status(&self, fd: &impl AsDescriptor<Self>, policy: &EncryptionPolicy) -> io::Result<KeyStatus> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::EncryptionKeyStatus, _>(&|f| f.write_str("FS_IOC_GET_ENCRYPTION_KEY_STATUS"), |k| k.ioctl_get_encryption_key_status(fd, &policy.key))
    }
    #[inline]
    #[track_caller]
    fn set_times(&self, fd: &impl AsDescriptor<Self>, times: FileTimes) -> io::Result<()> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::SetTimes, _>(&|f| write!(f, "{times:?}"), |k| k.utimensat(fd, times))
    }
    #[inline]
    #[track_caller]
    fn sync_file_range(&self, fd: &impl AsDescriptor<Self>, offset: u64, len: u64, flags: SyncRangeFlags) -> io::Result<()> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::SyncFileRange, _>(&|f| write!(f, "{len} bytes at {offset}, {flags:?}"), |k| k.sync_file_range(fd, offset, len, flags))
    }
    #[inline]
    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        self.std_file()?;
        fs::read(path)
    }
    #[inline]
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        self.std_file()?;
        fs::read_to_string(path)
    }
    #[inline]
    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        self.std_file()?;
        fs::write(path, bytes)
    }
    #[inline]
    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
        self.std_file()?;
        read_dir_of(path.as_ref())
    }
    #[inline]
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        self.std_file()?;
        fs::metadata(path).map(|m| Metadata::from(&m))
    }
    #[inline]
    fn statfs(&self, path: impl AsRef<Path>) -> io::Result<StatFs> {
        self.std_file()?;
        statfs_of(path.as_ref())
    }
    #[inline]
    #[track_caller]
    fn sync_all(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        let fd = file.as_descriptor().fd()?;
        self.typed::<fs_calls::SyncAll, _>(&|f| f.write_str("data and metadata"), |k| k.fsync(fd))
    }
    #[inline]
    #[track_caller]
    fn sync_data(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        let fd = file.as_descriptor().fd()?;
        self.typed::<fs_calls::SyncData, _>(&|f| f.write_str("data"), |k| k.fdatasync(fd))
    }
    #[inline]
    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.std_file()?;
        fs::create_dir_all(path)
    }
    #[inline]
    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.std_file()?;
        fs::remove_file(path)
    }
    #[inline]
    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        self.std_file()?;
        fs::rename(from, to)
    }
    #[inline]
    fn real_path(&self, path: impl AsRef<Path>) -> Option<PathBuf> {
        Some(path.as_ref().to_path_buf())
    }
    #[inline]
    fn read_link(&self, path: impl AsRef<Path>) -> io::Result<PathBuf> {
        self.std_file()?;
        fs::read_link(path)
    }
    #[inline]
    fn symlink_metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        self.std_file()?;
        fs::symlink_metadata(path).map(|m| Metadata::from(&m))
    }
    #[inline]
    fn hard_link(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        self.std_file()?;
        fs::hard_link(from, to)
    }
    #[inline]
    fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.std_file()?;
        fs::remove_dir(path)
    }
    #[inline]
    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<StdDir> {
        self.std_file()?;
        sys::open_dir(path.as_ref()).map(StdDir)
    }
    #[inline]
    fn open_at(&self, dir: &StdDir, name: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<fs::File> {
        self.std_file()?;
        fs::OpenOptions::from(opts).open(at(dir, name.as_ref()))
    }
    #[inline]
    fn link_at(&self, from: &impl AsDescriptor<Self>, dir: &StdDir, name: impl AsRef<Path>) -> io::Result<()> {
        self.std_file()?;
        sys::link_fd(from.as_descriptor().fd()?, dir.as_fd(), name.as_ref())
    }
    #[inline]
    fn unlink_at(&self, dir: &StdDir, name: impl AsRef<Path>, flags: UnlinkFlags) -> io::Result<()> {
        self.std_file()?;
        sys::unlink_at(dir.as_fd(), name.as_ref(), flags.bits())
    }
    #[inline]
    fn stat_at(&self, dir: &StdDir, name: impl AsRef<Path>, flags: StatFlags) -> io::Result<Metadata> {
        self.std_file()?;
        sys::stat_at(dir.as_fd(), name.as_ref(), flags.bits())
    }
    #[inline]
    #[track_caller]
    fn fstat(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Metadata> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::Fstat, _>(&|f| f.write_str("the descriptor"), |k| k.fstat(fd))
    }
    #[inline]
    #[track_caller]
    fn fstatfs(&self, fd: &impl AsDescriptor<Self>) -> io::Result<StatFs> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::Fstatfs, _>(&|f| f.write_str("the descriptor's filesystem"), |k| k.fstatfs(fd))
    }
    #[inline]
    #[track_caller]
    fn statx(&self, fd: &impl AsDescriptor<Self>, mask: StatxMask) -> io::Result<Statx> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::Statx, _>(&|f| write!(f, "{mask:?}"), |k| {
            // Below pidfs, every pidfd's `statx` names one anonymous inode: two processes would
            // read as the same one, so a pidfd's identity is refused rather than answered.
            if let Err(below) = kernel::has(k, KernelFeature::PidfsIdentity)
                && k.admits_real(RawCall::StdFile)
                && is_pidfd(fd)
            {
                return Err(below);
            }
            k.statx(fd, mask)
        })
    }
    #[inline]
    #[track_caller]
    fn set_len(&self, fd: &impl AsDescriptor<Self>, len: u64) -> io::Result<()> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::SetLen, _>(&|f| write!(f, "{len} bytes"), |k| k.ftruncate(fd, len))
    }
    #[inline]
    #[track_caller]
    fn fallocate(&self, fd: &impl AsDescriptor<Self>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
        let fd = fd.as_descriptor().fd()?;
        self.typed::<fs_calls::Fallocate, _>(&|f| write!(f, "{len} bytes at {at}, {mode:?}"), |k| {
            if mode.contains(FallocateFlags::WRITE_ZEROES) {
                kernel::has(k, KernelFeature::WriteZeroes)?;
            }
            k.fallocate(fd, mode, at, len)
        })
    }
    #[inline]
    fn xattr_get(&self, fd: &impl AsDescriptor<Self>, name: &CStr, buf: &mut [u8]) -> io::Result<usize> {
        self.std_file()?;
        sys::xattr_get(fd.as_descriptor().fd()?, name, buf)
    }
    #[inline]
    fn xattr_set(&self, fd: &impl AsDescriptor<Self>, name: &CStr, value: &[u8], flags: XattrFlags) -> io::Result<()> {
        self.std_file()?;
        sys::xattr_set(fd.as_descriptor().fd()?, name, value, flags.bits())
    }
    #[inline]
    fn flock(&self, fd: &impl AsDescriptor<Self>, op: FlockOp) -> io::Result<()> {
        self.std_file()?;
        sys::flock(fd.as_descriptor().fd()?, op.bits())
    }
    #[inline]
    fn ofd_lock(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<()> {
        self.std_file()?;
        sys::ofd(fd.as_descriptor().fd()?, OfdCommand::Set, lock).map(drop)
    }
    #[inline]
    fn ofd_query(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<OfdLock> {
        self.std_file()?;
        sys::ofd(fd.as_descriptor().fd()?, OfdCommand::Get, lock)
    }
    #[inline]
    fn open_by_handle_at(&self, mount: &impl AsDescriptor<Self>, handle: &FileHandle, opts: &OpenOptions) -> io::Result<fs::File> {
        self.std_file()?;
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

/// Answers whether `fd` is a pidfd, by the name `/proc` gives it (the same with and without
/// pidfs).
fn is_pidfd(fd: BorrowedFd<'_>) -> bool {
    fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).is_ok_and(|link| link.as_os_str() == "anon_inode:[pidfd]")
}
