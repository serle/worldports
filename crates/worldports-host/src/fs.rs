//! `Host`'s files: `std::fs` and the kernel's `*at` and descriptor calls.

use core::{
    ffi::CStr,
    fmt::{self, Formatter},
    ptr,
};
use std::{
    fs::{self, FileType},
    io::{self, IoSlice, IoSliceMut},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::{Path, PathBuf},
    string::String,
    vec::Vec,
};

use crate::{
    Kernel, Linux, RawCall, TypedCall,
    kernel::{self, Entered, refused},
    linux::fs::{self as sys, OfdCommand},
};
use worldports::{
    AsDescriptor, DirEntry, EncryptionPolicy, FallocateFlags, FileFlags, FileHandle, FileKind, FileTimes, FlockOp, Fs, KernelFeature, KeyStatus, Leak, Metadata, OfdLock, OpenOptions, Reach,
    RenameFlags, RwFlags, StatFlags, StatFs, Statx, StatxMask, SyncRangeFlags, SystemCall, UnlinkFlags, XattrFlags, fs_calls,
};

/// [`Host`]'s files: `std::fs`, and the storage calls through a [`Kernel`].
///
/// Every call is made between its kernel's `enter` and `leave`, so a kernel that faults a typed
/// call (`fs.sync_data`, `fs.read_to_string`) makes it answer the kernel's error. The storage calls
/// (positional I/O, `statx`, `fstat`, `fstatfs`, `fallocate`, `ftruncate`, `renameat2`, the `ioctl`
/// reads, `futimens`, `fsync`, `fdatasync`, `sync_file_range`) are then the kernel's own methods.
/// The whole-file and path calls are `std::fs`'s, and the locks, extended attributes and
/// `open_by_handle_at` raw calls: each is made only when the kernel admits [`RawCall::StdFile`].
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

    /// Makes the typed call `C` around `body`, between the kernel's `enter` and `leave`.
    #[inline]
    #[track_caller]
    fn typed<C: SystemCall, T>(&self, detail: &dyn Fn(&mut Formatter<'_>) -> fmt::Result, body: impl FnOnce(&K) -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::system::<C>(detail);
        self.kernel.enter(&info)?;
        let entered = Entered::new(&self.kernel, &info);
        let answer = body(&self.kernel);
        entered.leave(answer.as_ref().map(drop));
        answer
    }

    /// Makes the typed call `C` whose `body` is `std::fs`'s or a raw call no `Kernel` method names:
    /// `Unsupported` when the kernel does not admit [`RawCall::StdFile`].
    #[inline]
    #[track_caller]
    fn std_file<C: SystemCall, T>(&self, detail: &dyn Fn(&mut Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        self.typed::<C, T>(detail, |k| if k.admits_real(RawCall::StdFile) { body() } else { Err(refused(RawCall::StdFile)) })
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
    #[track_caller]
    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<fs::File> {
        let path = path.as_ref();
        self.std_file::<fs_calls::Open, _>(&|f| write!(f, "{}", path.display()), || fs::OpenOptions::from(opts).open(path))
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
        self.typed::<fs_calls::FileFlags, _>(&|f| f.write_str("FS_IOC_GETFLAGS"), |k| k.ioctl_getflags(fd.as_descriptor().fd()?))
    }
    #[inline]
    #[track_caller]
    fn encryption_policy(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Option<EncryptionPolicy>> {
        self.typed::<fs_calls::EncryptionPolicy, _>(&|f| f.write_str("FS_IOC_GET_ENCRYPTION_POLICY_EX"), |k| k.ioctl_get_encryption_policy(fd.as_descriptor().fd()?))
    }
    #[inline]
    #[track_caller]
    fn encryption_key_status(&self, fd: &impl AsDescriptor<Self>, policy: &EncryptionPolicy) -> io::Result<KeyStatus> {
        self.typed::<fs_calls::EncryptionKeyStatus, _>(&|f| f.write_str("FS_IOC_GET_ENCRYPTION_KEY_STATUS"), |k| {
            k.ioctl_get_encryption_key_status(fd.as_descriptor().fd()?, &policy.key)
        })
    }
    #[inline]
    #[track_caller]
    fn set_times(&self, fd: &impl AsDescriptor<Self>, times: FileTimes) -> io::Result<()> {
        self.typed::<fs_calls::SetTimes, _>(&|f| write!(f, "{times:?}"), |k| k.utimensat(fd.as_descriptor().fd()?, times))
    }
    #[inline]
    #[track_caller]
    fn sync_file_range(&self, fd: &impl AsDescriptor<Self>, offset: u64, len: u64, flags: SyncRangeFlags) -> io::Result<()> {
        self.typed::<fs_calls::SyncFileRange, _>(&|f| write!(f, "{len} bytes at {offset}, {flags:?}"), |k| {
            k.sync_file_range(fd.as_descriptor().fd()?, offset, len, flags)
        })
    }
    #[inline]
    #[track_caller]
    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let path = path.as_ref();
        self.std_file::<fs_calls::Read, _>(&|f| write!(f, "{}", path.display()), || fs::read(path))
    }
    #[inline]
    #[track_caller]
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        let path = path.as_ref();
        self.std_file::<fs_calls::ReadToString, _>(&|f| write!(f, "{}", path.display()), || fs::read_to_string(path))
    }
    #[inline]
    #[track_caller]
    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        let (path, bytes) = (path.as_ref(), bytes.as_ref());
        self.std_file::<fs_calls::Write, _>(&|f| write!(f, "{} bytes to {}", bytes.len(), path.display()), || fs::write(path, bytes))
    }
    #[inline]
    #[track_caller]
    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
        let path = path.as_ref();
        self.std_file::<fs_calls::ReadDir, _>(&|f| write!(f, "{}", path.display()), || read_dir_of(path))
    }
    #[inline]
    #[track_caller]
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let path = path.as_ref();
        self.std_file::<fs_calls::Metadata, _>(&|f| write!(f, "{}", path.display()), || fs::metadata(path).map(|m| Metadata::from(&m)))
    }
    #[inline]
    #[track_caller]
    fn statfs(&self, path: impl AsRef<Path>) -> io::Result<StatFs> {
        let path = path.as_ref();
        self.std_file::<fs_calls::Statfs, _>(&|f| write!(f, "{}", path.display()), || statfs_of(path))
    }
    #[inline]
    #[track_caller]
    fn sync_all(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        self.typed::<fs_calls::SyncAll, _>(&|f| f.write_str("data and metadata"), |k| k.fsync(file.as_descriptor().fd()?))
    }
    #[inline]
    #[track_caller]
    fn sync_data(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        self.typed::<fs_calls::SyncData, _>(&|f| f.write_str("data"), |k| k.fdatasync(file.as_descriptor().fd()?))
    }
    #[inline]
    #[track_caller]
    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        self.std_file::<fs_calls::CreateDirAll, _>(&|f| write!(f, "{}", path.display()), || fs::create_dir_all(path))
    }
    #[inline]
    #[track_caller]
    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        self.std_file::<fs_calls::RemoveFile, _>(&|f| write!(f, "{}", path.display()), || fs::remove_file(path))
    }
    #[inline]
    #[track_caller]
    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let (from, to) = (from.as_ref(), to.as_ref());
        self.std_file::<fs_calls::Rename, _>(&|f| write!(f, "{} to {}", from.display(), to.display()), || fs::rename(from, to))
    }
    #[inline]
    fn real_path(&self, path: impl AsRef<Path>) -> Option<PathBuf> {
        Some(path.as_ref().to_path_buf())
    }
    #[inline]
    #[track_caller]
    fn read_link(&self, path: impl AsRef<Path>) -> io::Result<PathBuf> {
        let path = path.as_ref();
        self.std_file::<fs_calls::ReadLink, _>(&|f| write!(f, "{}", path.display()), || fs::read_link(path))
    }
    #[inline]
    #[track_caller]
    fn symlink_metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let path = path.as_ref();
        self.std_file::<fs_calls::SymlinkMetadata, _>(&|f| write!(f, "{}", path.display()), || fs::symlink_metadata(path).map(|m| Metadata::from(&m)))
    }
    #[inline]
    #[track_caller]
    fn hard_link(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let (from, to) = (from.as_ref(), to.as_ref());
        self.std_file::<fs_calls::HardLink, _>(&|f| write!(f, "{} to {}", from.display(), to.display()), || fs::hard_link(from, to))
    }
    #[inline]
    #[track_caller]
    fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        self.std_file::<fs_calls::RemoveDir, _>(&|f| write!(f, "{}", path.display()), || fs::remove_dir(path))
    }
    #[inline]
    #[track_caller]
    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<StdDir> {
        let path = path.as_ref();
        self.std_file::<fs_calls::OpenDir, _>(&|f| write!(f, "{}", path.display()), || sys::open_dir(path).map(StdDir))
    }
    #[inline]
    #[track_caller]
    fn open_at(&self, dir: &StdDir, name: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<fs::File> {
        let name = name.as_ref();
        self.std_file::<fs_calls::OpenAt, _>(&|f| write!(f, "{}", name.display()), || fs::OpenOptions::from(opts).open(at(dir, name)))
    }
    #[inline]
    #[track_caller]
    fn link_at(&self, from: &impl AsDescriptor<Self>, dir: &StdDir, name: impl AsRef<Path>) -> io::Result<()> {
        let name = name.as_ref();
        self.std_file::<fs_calls::LinkAt, _>(&|f| write!(f, "{}", name.display()), || sys::link_fd(from.as_descriptor().fd()?, dir.as_fd(), name))
    }
    #[inline]
    #[track_caller]
    fn unlink_at(&self, dir: &StdDir, name: impl AsRef<Path>, flags: UnlinkFlags) -> io::Result<()> {
        let name = name.as_ref();
        self.std_file::<fs_calls::UnlinkAt, _>(&|f| write!(f, "{}, {flags:?}", name.display()), || sys::unlink_at(dir.as_fd(), name, flags.bits()))
    }
    #[inline]
    #[track_caller]
    fn stat_at(&self, dir: &StdDir, name: impl AsRef<Path>, flags: StatFlags) -> io::Result<Metadata> {
        let name = name.as_ref();
        self.std_file::<fs_calls::StatAt, _>(&|f| write!(f, "{}, {flags:?}", name.display()), || sys::stat_at(dir.as_fd(), name, flags.bits()))
    }
    #[inline]
    #[track_caller]
    fn fstat(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Metadata> {
        self.typed::<fs_calls::Fstat, _>(&|f| f.write_str("the descriptor"), |k| k.fstat(fd.as_descriptor().fd()?))
    }
    #[inline]
    #[track_caller]
    fn fstatfs(&self, fd: &impl AsDescriptor<Self>) -> io::Result<StatFs> {
        self.typed::<fs_calls::Fstatfs, _>(&|f| f.write_str("the descriptor's filesystem"), |k| k.fstatfs(fd.as_descriptor().fd()?))
    }
    #[inline]
    #[track_caller]
    fn statx(&self, fd: &impl AsDescriptor<Self>, mask: StatxMask) -> io::Result<Statx> {
        self.typed::<fs_calls::Statx, _>(&|f| write!(f, "{mask:?}"), |k| {
            let fd = fd.as_descriptor().fd()?;
            // Below pidfs, every pidfd's `statx` names one anonymous inode: two processes would
            // read as the same one, so a pidfd's identity is refused rather than answered.
            if let Err(below) = kernel::has(k, KernelFeature::PidfsIdentity)
                && k.admits_real(RawCall::PidfdSendSignal)
                && is_pidfd(k, fd)
            {
                return Err(below);
            }
            k.statx(fd, mask)
        })
    }
    #[inline]
    #[track_caller]
    fn set_len(&self, fd: &impl AsDescriptor<Self>, len: u64) -> io::Result<()> {
        self.typed::<fs_calls::SetLen, _>(&|f| write!(f, "{len} bytes"), |k| k.ftruncate(fd.as_descriptor().fd()?, len))
    }
    #[inline]
    #[track_caller]
    fn fallocate(&self, fd: &impl AsDescriptor<Self>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
        self.typed::<fs_calls::Fallocate, _>(&|f| write!(f, "{len} bytes at {at}, {mode:?}"), |k| {
            if mode.contains(FallocateFlags::WRITE_ZEROES) {
                kernel::has(k, KernelFeature::WriteZeroes)?;
            }
            k.fallocate(fd.as_descriptor().fd()?, mode, at, len)
        })
    }
    #[inline]
    #[track_caller]
    fn xattr_get(&self, fd: &impl AsDescriptor<Self>, name: &CStr, buf: &mut [u8]) -> io::Result<usize> {
        self.std_file::<fs_calls::XattrGet, _>(&|f| write!(f, "{} {name:?}", fd.as_descriptor()), || sys::xattr_get(fd.as_descriptor().fd()?, name, buf))
    }
    #[inline]
    #[track_caller]
    fn xattr_set(&self, fd: &impl AsDescriptor<Self>, name: &CStr, value: &[u8], flags: XattrFlags) -> io::Result<()> {
        self.std_file::<fs_calls::XattrSet, _>(&|f| write!(f, "{} {name:?}, {} bytes, {flags:?}", fd.as_descriptor(), value.len()), || {
            sys::xattr_set(fd.as_descriptor().fd()?, name, value, flags.bits())
        })
    }
    #[inline]
    #[track_caller]
    fn flock(&self, fd: &impl AsDescriptor<Self>, op: FlockOp) -> io::Result<()> {
        self.std_file::<fs_calls::Flock, _>(&|f| write!(f, "{} {op:?}", fd.as_descriptor()), || sys::flock(fd.as_descriptor().fd()?, op.bits()))
    }
    #[inline]
    #[track_caller]
    fn ofd_lock(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<()> {
        self.std_file::<fs_calls::OfdLock, _>(&|f| write!(f, "{} {lock:?}", fd.as_descriptor()), || {
            sys::ofd(fd.as_descriptor().fd()?, OfdCommand::Set, lock).map(drop)
        })
    }
    #[inline]
    #[track_caller]
    fn ofd_query(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<OfdLock> {
        self.std_file::<fs_calls::OfdQuery, _>(&|f| write!(f, "{} {lock:?}", fd.as_descriptor()), || sys::ofd(fd.as_descriptor().fd()?, OfdCommand::Get, lock))
    }
    #[inline]
    #[track_caller]
    fn open_by_handle_at(&self, mount: &impl AsDescriptor<Self>, handle: &FileHandle, opts: &OpenOptions) -> io::Result<fs::File> {
        self.std_file::<fs_calls::OpenByHandleAt, _>(&|f| f.write_str("the handle"), || {
            sys::open_by_handle_file(mount.as_descriptor().fd()?, handle, &fs::OpenOptions::from(opts))
        })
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

/// Answers whether `fd` is a pidfd, with no `/proc`: `pidfd_send_signal` with signal 0 sends
/// nothing and refuses any other descriptor with `EBADF` (since 5.1, with and without pidfs). A
/// pidfd answers 0, `ESRCH` for a process that has ended, or `EPERM` for one the caller may not
/// signal.
fn is_pidfd<K: Kernel>(k: &K, fd: BorrowedFd<'_>) -> bool {
    !k.pidfd_send_signal(fd, worldports::Signal::from_raw(0)).is_err_and(|e| e.raw_os_error() == Some(libc::EBADF))
}
