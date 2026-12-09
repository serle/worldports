//! The files part: `Fs`, the values its calls return, and `Host`'s `StdFs`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::{
    ffi::OsString,
    fs::{self, FileType},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
};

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

/// The files: everything named by a path, read and written whole.
///
/// Each call mirrors the `std::fs` function of the same name and answers as it does, errors
/// included: a missing file is `io::ErrorKind::NotFound`. A program writes
/// `w.fs().read_to_string(path)` where it would have written `std::fs::read_to_string(path)`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a files part: it does not implement `Fs`",
    label = "a files part implements `read`, `write`, `metadata` and the other whole-file calls"
)]
pub trait Fs: Clone + Send + Sync {
    /// Returns the whole file's bytes.
    ///
    /// # Errors
    ///
    /// As `std::fs::read`.
    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>>;

    /// Returns the whole file as UTF-8 text.
    ///
    /// # Errors
    ///
    /// As `std::fs::read_to_string`: `InvalidData` when the file is not UTF-8.
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String>;

    /// Replaces the file's contents with `bytes`, creating the file when it does not exist.
    ///
    /// # Errors
    ///
    /// As `std::fs::write`.
    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()>;

    /// Returns the entries of a directory, in no particular order, without `.` and `..`.
    ///
    /// # Errors
    ///
    /// As `std::fs::read_dir`, and as reading each entry.
    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>>;

    /// Returns the path's metadata, following symbolic links.
    ///
    /// # Errors
    ///
    /// As `std::fs::metadata`.
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata>;

    /// Creates a directory and every missing parent.
    ///
    /// # Errors
    ///
    /// As `std::fs::create_dir_all`.
    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()>;

    /// Removes a file.
    ///
    /// # Errors
    ///
    /// As `std::fs::remove_file`.
    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()>;

    /// Renames a file or directory, replacing `to` when it exists: a file by a file, or an empty
    /// directory by a directory.
    ///
    /// # Errors
    ///
    /// As `std::fs::rename`.
    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()>;
}

/// [`Host`](struct@crate::Host)'s files: `std::fs`. Zero-sized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdFs;

impl Fs for StdFs {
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
        fs::read_dir(path)?.map(|e| e.and_then(|e| Ok(DirEntry::new(e.file_name(), kind_of(e.file_type()?))))).collect()
    }

    #[inline]
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        fs::metadata(path).map(|m| Metadata::from(&m))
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
