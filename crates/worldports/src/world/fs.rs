//! The files part: `Fs`, the values its calls take and return.

use core::ffi::CStr;
use std::{
    ffi::OsString,
    fs::{self, FileType},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    string::String,
    vec::Vec,
};

use super::{AsDescriptor, Descriptors, FallocateFlags, FileHandle, FileReader, FileWriter, FlockOp, Leak, OfdLock, StatFlags, Statx, StatxMask, UnlinkFlags, XattrFlags, unsupported};

/// One entry of a directory listing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DirEntry {
    /// The entry's file name, without its directory.
    pub name: OsString,
    /// What the entry is, not following a symbolic link.
    pub kind: FileKind,
}

impl DirEntry {
    /// Returns the entry `name`, of kind `kind`.
    #[must_use]
    pub fn new(name: impl Into<OsString>, kind: FileKind) -> Self {
        Self { name: name.into(), kind }
    }
}

/// What a path names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FileKind {
    /// A regular file.
    File,
    /// A directory.
    Dir,
    /// A symbolic link.
    Symlink,
    /// Anything else: a device, a socket, a pipe.
    Other,
}

/// A path's metadata: its length, its kind and which file it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Metadata {
    /// The length in bytes.
    pub len: u64,
    /// What the path names.
    pub kind: FileKind,
    /// Which file it is: its device and inode.
    pub id: FileId,
}

impl Metadata {
    /// Returns the metadata of file `id`, of kind `kind` and `len` bytes long.
    #[must_use]
    pub const fn new(len: u64, kind: FileKind, id: FileId) -> Self {
        Self { len, kind, id }
    }
}

/// Reads `std::fs` metadata as a world's [`Metadata`].
impl From<&fs::Metadata> for Metadata {
    fn from(m: &fs::Metadata) -> Self {
        Self::new(m.len(), kind_of(m.file_type()), FileId::new(m.dev(), m.ino()))
    }
}

/// A file's identity within a boot: the device it lives on and its inode there (`st_dev`,
/// `st_ino`). Two paths name the same file when their ids are equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub struct FileId {
    /// The device, as `makedev(major, minor)` packs it (`st_dev`).
    pub dev: u64,
    /// The inode (`st_ino`).
    pub ino: u64,
}

impl FileId {
    /// Returns the identity of inode `ino` on device `dev`.
    #[must_use]
    pub const fn new(dev: u64, ino: u64) -> Self {
        Self { dev, ino }
    }
}

/// A filesystem's facts (`statfs`): its type tells hugetlbfs and tmpfs apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StatFs {
    /// The filesystem's magic number (`f_type`).
    pub fs_type: u64,
    /// The block size in bytes.
    pub block_size: u64,
    /// The blocks in all.
    pub blocks: u64,
    /// The free blocks.
    pub blocks_free: u64,
}

/// How [`Fs::open`] opens a file: `std::fs::OpenOptions`'s builder, with a getter for every
/// option, so any world can read what was asked.
///
/// `std::fs::OpenOptions` has no getters: a world that does not open a real file could not tell
/// what a program asked for. This type carries the same options, plus `mode` and
/// `custom_flags` (`O_TMPFILE`, `O_NOFOLLOW`), and converts into std's for a world that does.
///
/// ```
/// use worldports::OpenOptions;
///
/// let mut opts = OpenOptions::new();
/// opts.write(true).create(true).mode(0o640);
/// assert!(opts.is_write() && opts.is_create() && !opts.is_truncate());
/// assert_eq!(opts.mode_bits(), 0o640);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(clippy::struct_excessive_bools, reason = "the options are std's, one flag each")]
pub struct OpenOptions {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
    mode: u32,
    custom_flags: i32,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenOptions {
    /// Returns options with nothing set and mode `0o666`, as `std::fs::OpenOptions::new`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
            mode: 0o666,
            custom_flags: 0,
        }
    }
    /// Sets read access.
    pub const fn read(&mut self, on: bool) -> &mut Self {
        self.read = on;
        self
    }
    /// Sets write access.
    pub const fn write(&mut self, on: bool) -> &mut Self {
        self.write = on;
        self
    }
    /// Sets append mode: every write goes to the end.
    pub const fn append(&mut self, on: bool) -> &mut Self {
        self.append = on;
        self
    }
    /// Truncates the file to length 0 on open.
    pub const fn truncate(&mut self, on: bool) -> &mut Self {
        self.truncate = on;
        self
    }
    /// Creates the file when it does not exist.
    pub const fn create(&mut self, on: bool) -> &mut Self {
        self.create = on;
        self
    }
    /// Creates the file, failing when it exists (`O_EXCL`).
    pub const fn create_new(&mut self, on: bool) -> &mut Self {
        self.create_new = on;
        self
    }
    /// Sets the permission bits a created file gets, before the umask.
    pub const fn mode(&mut self, mode: u32) -> &mut Self {
        self.mode = mode;
        self
    }
    /// Adds `open(2)` flags beyond the options above (`O_TMPFILE`, `O_NOFOLLOW`); the access
    /// mode bits are ignored, as std ignores them.
    pub const fn custom_flags(&mut self, flags: i32) -> &mut Self {
        self.custom_flags = flags;
        self
    }
    /// Returns whether read access was asked for.
    #[must_use]
    pub const fn is_read(&self) -> bool {
        self.read
    }
    /// Returns whether write access was asked for.
    #[must_use]
    pub const fn is_write(&self) -> bool {
        self.write
    }
    /// Returns whether append mode was asked for.
    #[must_use]
    pub const fn is_append(&self) -> bool {
        self.append
    }
    /// Returns whether truncation was asked for.
    #[must_use]
    pub const fn is_truncate(&self) -> bool {
        self.truncate
    }
    /// Returns whether creation was asked for.
    #[must_use]
    pub const fn is_create(&self) -> bool {
        self.create
    }
    /// Returns whether exclusive creation was asked for.
    #[must_use]
    pub const fn is_create_new(&self) -> bool {
        self.create_new
    }
    /// Returns the permission bits a created file gets, before the umask.
    #[must_use]
    pub const fn mode_bits(&self) -> u32 {
        self.mode
    }
    /// Returns the extra `open(2)` flags.
    #[must_use]
    pub const fn custom_flags_bits(&self) -> i32 {
        self.custom_flags
    }
}

/// The same options, for `std::fs::File::options`-style opening on the real filesystem.
impl From<&OpenOptions> for fs::OpenOptions {
    fn from(o: &OpenOptions) -> Self {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut std = Self::new();
        std.read(o.read)
            .write(o.write)
            .append(o.append)
            .truncate(o.truncate)
            .create(o.create)
            .create_new(o.create_new)
            .mode(o.mode)
            .custom_flags(o.custom_flags);
        std
    }
}

/// The files: everything named by a path, open files and directories, and the durability of
/// what is written there (`fsync`).
///
/// Each call mirrors the `std::fs` function or the kernel call of the same name and answers as it
/// does, errors included: a missing file is `io::ErrorKind::NotFound`. A program writes
/// `w.fs().read_to_string(path)` where it would have written `std::fs::read_to_string(path)`.
///
/// Every call has a default answering `ErrorKind::Unsupported` (`read_to_string` reads through
/// `read`), so a test double implements only the calls its test reaches. A call on an open
/// resource takes `&impl AsDescriptor<Self>`: a file or directory of this part, or a resource of
/// a sibling part its world lets cross.
///
/// ```
/// use std::{collections::HashMap, io, path::Path, sync::{Arc, Mutex}};
///
/// use worldports::{Descriptors, Fs, Leak};
///
/// /// An in-memory store of whole files; it opens none.
/// #[derive(Clone, Default)]
/// struct Files(Arc<Mutex<HashMap<String, Vec<u8>>>>);
///
/// impl Descriptors for Files {
///     type Descriptor<'a> = ();
/// }
/// impl Fs for Files {
///     type File = Blob;
///     type Dir = NoDir;
///     fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
///         let files = self.0.lock().map_err(|_| io::Error::other("poisoned"))?;
///         files.get(&*path.as_ref().to_string_lossy()).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
///     }
///     fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
///         let mut files = self.0.lock().map_err(|_| io::Error::other("poisoned"))?;
///         files.insert(path.as_ref().to_string_lossy().into_owned(), bytes.as_ref().to_vec());
///         Ok(())
///     }
/// }
/// # /// An open file of the store, never made in this example.
/// # struct Blob;
/// # impl Leak for Blob {}
/// # impl worldports::AsDescriptor<Files> for Blob { fn as_descriptor(&self) {} }
/// # /// The store has no directories.
/// # struct NoDir;
/// # impl Leak for NoDir {}
/// # impl worldports::AsDescriptor<Files> for NoDir { fn as_descriptor(&self) {} }
///
/// let fs = Files::default();
/// fs.write("/desk/spx.close", "5912.25")?;
/// assert_eq!(fs.read_to_string("/desk/spx.close")?, "5912.25");
/// assert_eq!(fs.sync_all(&NoDir).unwrap_err().kind(), io::ErrorKind::Unsupported);
/// # Ok::<(), io::Error>(())
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a files part: it does not implement `Fs`",
    label = "a files part names its `File` and `Dir`, and answers the calls its world reaches"
)]
pub trait Fs: Clone + Send + Sync + Sized + Descriptors {
    /// An open file: a handle with no I/O of its own; [`Fs::reader`] and [`Fs::writer`] give it
    /// `std::io`.
    type File: Send + Sync + Leak + AsDescriptor<Self>;
    /// An open directory, the base of the `*at` calls.
    type Dir: Send + Sync + Leak + AsDescriptor<Self>;
    /// Opens `path` as `opts` say, `custom_flags` included (`O_TMPFILE`, `O_NOFOLLOW`).
    ///
    /// # Errors
    /// As `std::fs::OpenOptions::open`.
    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<Self::File> {
        let _ = (path, opts);
        Err(unsupported())
    }
    /// Reads the whole file.
    ///
    /// # Errors
    /// As `std::fs::read`.
    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Reads the whole file as UTF-8.
    ///
    /// # Errors
    /// As `std::fs::read_to_string`.
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        String::from_utf8(self.read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
    /// Replaces the file's contents with `bytes`, creating it.
    ///
    /// # Errors
    /// As `std::fs::write`.
    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        let _ = (path, bytes);
        Err(unsupported())
    }
    /// Lists the entries of a directory.
    ///
    /// # Errors
    /// As `std::fs::read_dir`.
    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Returns the path's metadata, following links.
    ///
    /// # Errors
    /// As `std::fs::metadata`.
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Returns the facts of the filesystem holding `path`.
    ///
    /// # Errors
    /// As `statfs(2)`.
    fn statfs(&self, path: impl AsRef<Path>) -> io::Result<StatFs> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Makes the file's data and metadata durable (`fsync`), on any descriptor of a file or a
    /// directory: a `File`, a `Dir`, a library's own `OwnedFd`. The one door to `fsync`.
    ///
    /// # Errors
    /// As `fsync(2)`.
    fn sync_all(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        let _ = (file,);
        Err(unsupported())
    }
    /// Makes the file's data durable (`fdatasync`), on any descriptor of a file.
    ///
    /// # Errors
    /// As `fdatasync(2)`.
    fn sync_data(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        let _ = (file,);
        Err(unsupported())
    }
    /// Creates a directory and its parents.
    ///
    /// # Errors
    /// As `std::fs::create_dir_all`.
    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Removes a file.
    ///
    /// # Errors
    /// As `std::fs::remove_file`.
    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Renames a file or directory.
    ///
    /// # Errors
    /// As `std::fs::rename`.
    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let _ = (from, to);
        Err(unsupported())
    }
    /// Returns the real path of `path`, for code that does not go through the world (a C
    /// library's `open`, a third-party crate that takes a directory): the same file. A world on
    /// the real filesystem answers `path` itself; a world that keeps its files under a directory
    /// of its own answers the path there; a world with no real file behind `path` answers `None`.
    fn real_path(&self, path: impl AsRef<Path>) -> Option<PathBuf> {
        let _ = (path,);
        None
    }
    /// Reads the target of a symbolic link.
    ///
    /// # Errors
    /// As `std::fs::read_link`.
    fn read_link(&self, path: impl AsRef<Path>) -> io::Result<PathBuf> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Returns the path's metadata, not following a final link.
    ///
    /// # Errors
    /// As `std::fs::symlink_metadata`.
    fn symlink_metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Creates a second name `to` for the file `from`.
    ///
    /// # Errors
    /// As `std::fs::hard_link`.
    fn hard_link(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let _ = (from, to);
        Err(unsupported())
    }
    /// Removes an empty directory.
    ///
    /// # Errors
    /// As `std::fs::remove_dir`.
    fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Opens a directory, for the `*at` calls and a directory `fsync` (`sync_all`).
    ///
    /// # Errors
    /// As `open(O_DIRECTORY)`.
    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<Self::Dir> {
        let _ = (path,);
        Err(unsupported())
    }
    /// Opens `name` relative to `dir` (`openat`).
    ///
    /// # Errors
    /// As `openat(2)`.
    fn open_at(&self, dir: &Self::Dir, name: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<Self::File> {
        let _ = (dir, name, opts);
        Err(unsupported())
    }
    /// Links the open file `from` (an `O_TMPFILE` file) as `name` in `dir` (`linkat` through
    /// `/proc/self/fd`). A memfd is `EXDEV`, as the kernel answers: it lives on the kernel's
    /// internal mount.
    ///
    /// # Errors
    /// As `linkat(2)`.
    fn link_at(&self, from: &impl AsDescriptor<Self>, dir: &Self::Dir, name: impl AsRef<Path>) -> io::Result<()> {
        let _ = (from, dir, name);
        Err(unsupported())
    }
    /// Removes `name` from `dir` (`unlinkat`).
    ///
    /// # Errors
    /// As `unlinkat(2)`.
    fn unlink_at(&self, dir: &Self::Dir, name: impl AsRef<Path>, flags: UnlinkFlags) -> io::Result<()> {
        let _ = (dir, name, flags);
        Err(unsupported())
    }
    /// Returns the metadata of `name` in `dir` (`fstatat`).
    ///
    /// # Errors
    /// As `fstatat(2)`.
    fn stat_at(&self, dir: &Self::Dir, name: impl AsRef<Path>, flags: StatFlags) -> io::Result<Metadata> {
        let _ = (dir, name, flags);
        Err(unsupported())
    }
    /// Reads into `buf` from offset `at` of `file`, and returns the bytes read; 0 at the end
    /// (`pread(2)`). Positional: it moves no cursor, so threads share one file.
    ///
    /// # Errors
    /// As `pread(2)`.
    fn read_at(&self, file: &Self::File, buf: &mut [u8], at: u64) -> io::Result<usize> {
        let _ = (file, buf, at);
        Err(unsupported())
    }
    /// Writes `buf` at offset `at` of `file`, and returns the bytes written (`pwrite(2)`).
    ///
    /// # Errors
    /// As `pwrite(2)`.
    fn write_at(&self, file: &Self::File, buf: &[u8], at: u64) -> io::Result<usize> {
        let _ = (file, buf, at);
        Err(unsupported())
    }
    /// Returns an `io::Read + io::Seek` over `file` whose every read is a [`Fs::read_at`].
    fn reader<'a>(&'a self, file: &'a Self::File) -> FileReader<'a, Self> {
        FileReader::new(self, file)
    }
    /// Returns an `io::Write + io::Seek` over `file` whose every write is a [`Fs::write_at`].
    fn writer<'a>(&'a self, file: &'a Self::File) -> FileWriter<'a, Self> {
        FileWriter::new(self, file)
    }
    /// Returns the metadata of an open descriptor (`fstat`).
    ///
    /// # Errors
    /// As `fstat(2)`.
    fn fstat(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Metadata> {
        let _ = (fd,);
        Err(unsupported())
    }
    /// Returns the facts of the filesystem holding an open descriptor (`fstatfs`).
    ///
    /// # Errors
    /// As `fstatfs(2)`.
    fn fstatfs(&self, fd: &impl AsDescriptor<Self>) -> io::Result<StatFs> {
        let _ = (fd,);
        Err(unsupported())
    }
    /// Returns the fields `mask` asks for of an open descriptor (`statx` with `AT_EMPTY_PATH`).
    ///
    /// # Errors
    /// As `statx(2)`.
    fn statx(&self, fd: &impl AsDescriptor<Self>, mask: StatxMask) -> io::Result<Statx> {
        let _ = (fd, mask);
        Err(unsupported())
    }
    /// Sets the file's length (`ftruncate`).
    ///
    /// # Errors
    /// As `ftruncate(2)`.
    fn set_len(&self, fd: &impl AsDescriptor<Self>, len: u64) -> io::Result<()> {
        let _ = (fd, len);
        Err(unsupported())
    }
    /// Allocates, punches or zeroes `len` bytes at `at` (`fallocate`).
    ///
    /// # Errors
    /// As `fallocate(2)`.
    fn fallocate(&self, fd: &impl AsDescriptor<Self>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
        let _ = (fd, mode, at, len);
        Err(unsupported())
    }
    /// Reads the extended attribute `name` into `buf`, returning its length.
    ///
    /// # Errors
    /// As `fgetxattr(2)`.
    fn xattr_get(&self, fd: &impl AsDescriptor<Self>, name: &CStr, buf: &mut [u8]) -> io::Result<usize> {
        let _ = (fd, name, buf);
        Err(unsupported())
    }
    /// Writes the extended attribute `name`.
    ///
    /// # Errors
    /// As `fsetxattr(2)`.
    fn xattr_set(&self, fd: &impl AsDescriptor<Self>, name: &CStr, value: &[u8], flags: XattrFlags) -> io::Result<()> {
        let _ = (fd, name, value, flags);
        Err(unsupported())
    }
    /// Takes or releases a whole-file lock (`flock`).
    ///
    /// # Errors
    ///
    /// As `flock(2)`, the call it replaces: a blocking lock interrupted by a signal returns
    /// `EINTR`, which the caller retries.
    fn flock(&self, fd: &impl AsDescriptor<Self>, op: FlockOp) -> io::Result<()> {
        let _ = (fd, op);
        Err(unsupported())
    }
    /// Takes or releases a byte-range lock of the open file description (`F_OFD_SETLK`).
    ///
    /// # Errors
    /// As `fcntl(F_OFD_SETLK)`: `EAGAIN` when another description holds a conflicting lock;
    /// a waiting lock (`F_OFD_SETLKW`) interrupted by a signal returns `EINTR`, which the caller
    /// retries.
    fn ofd_lock(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<()> {
        let _ = (fd, lock);
        Err(unsupported())
    }
    /// Returns the first lock that would conflict with `lock`, or `lock` with kind `Unlocked`
    /// (`F_OFD_GETLK`).
    ///
    /// # Errors
    /// As `fcntl(F_OFD_GETLK)`.
    fn ofd_query(&self, fd: &impl AsDescriptor<Self>, lock: &OfdLock) -> io::Result<OfdLock> {
        let _ = (fd, lock);
        Err(unsupported())
    }
    /// Opens the file `handle` names on the mount `mount` is a descriptor of, as `opts` say: a
    /// file of the part like every other.
    ///
    /// On a world over the real kernel, `mount` may also be the kernel's sentinel
    /// `FD_PIDFS_ROOT` (-10002), which names the pidfs mount; a pidfs handle (`FILEID_KERNFS`, a
    /// pidfd's inode) then reopens the process's pidfd.
    ///
    /// # Errors
    /// As `open_by_handle_at(2)`: `ESTALE` for a handle whose file is gone (a pidfs handle of a
    /// process in another PID namespace among them).
    fn open_by_handle_at(&self, mount: &impl AsDescriptor<Self>, handle: &FileHandle, opts: &OpenOptions) -> io::Result<Self::File> {
        let _ = (mount, handle, opts);
        Err(unsupported())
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
