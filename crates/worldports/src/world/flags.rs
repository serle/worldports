//! The kernel's values the world's calls take and answer, as this crate's own types: each flag set
//! a `#[repr(transparent)]` newtype over the kernel's integer with named constants, so
//! the contract names no dependency's type.

use std::vec::Vec;

use super::{FileId, StatxAttributes};
use crate::WallTime;

/// Writes a flag set: the newtype, its constants, `empty`, `bits`, `from_bits_retain`,
/// `from_bits_truncate`, `union`, `contains`, `intersects`, `is_empty` and `|`.
macro_rules! flag_set {
    ($(#[$m:meta])* $name:ident($int:ty) { $($(#[$cm:meta])* $c:ident = $v:expr;)* }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(transparent)]
        pub struct $name($int);
        impl $name {
            $($(#[$cm])* pub const $c: Self = Self($v);)*
            /// Returns the empty set: no flag set.
            #[must_use]
            pub const fn empty() -> Self {
                Self(0)
            }
            /// Returns the set as the kernel's integer.
            #[must_use]
            pub const fn bits(self) -> $int {
                self.0
            }
            /// Creates the set with exactly the kernel's value `bits`, any bit kept.
            #[must_use]
            pub const fn from_bits_retain(bits: $int) -> Self {
                Self(bits)
            }
            /// Creates the set from `bits`, dropping every bit no constant names.
            #[must_use]
            pub const fn from_bits_truncate(bits: $int) -> Self {
                Self(bits & (0 $(| $v)*))
            }
            /// Returns whether no flag is set.
            #[must_use]
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }
            /// Returns whether any flag of `other` is set here.
            #[must_use]
            pub const fn intersects(self, other: Self) -> bool {
                self.0 & other.0 != 0
            }
            /// Returns the flags set in either set: `|` as a `const fn`.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }
            /// Returns whether every flag of `other` is set here.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }
        }
        impl core::ops::BitOr for $name {
            type Output = Self;
            fn bitor(self, rhs: Self) -> Self {
                Self(self.0 | rhs.0)
            }
        }
        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                let mut first = true;
                write!(f, "{}(", stringify!($name))?;
                $(if $v != 0 && self.0 & $v == $v {
                    if !first { f.write_str(" | ")?; }
                    f.write_str(stringify!($c))?;
                    first = false;
                })*
                if first { write!(f, "{:#x}", self.0)?; }
                f.write_str(")")
            }
        }
    };
}

pub(crate) use flag_set;

flag_set! {
    /// How `Fs::unlink_at` removes a name (`unlinkat(2)`'s flags).
    #[derive(Default)]
    UnlinkFlags(i32) {
        /// Removes a directory (`AT_REMOVEDIR`).
        REMOVE_DIR = 0x200;
    }
}

flag_set! {
    /// How `Fs::stat_at` reads a name (`fstatat(2)`'s flags).
    #[derive(Default)]
    StatFlags(i32) {
        /// Do not follow a final symbolic link (`AT_SYMLINK_NOFOLLOW`).
        SYMLINK_NOFOLLOW = 0x100;
        /// An empty name means the directory itself (`AT_EMPTY_PATH`).
        EMPTY_PATH = 0x1000;
    }
}

flag_set! {
    /// The fields `Fs::statx` asks for (`statx(2)`'s mask).
    #[derive(Default)]
    StatxMask(u32) {
        /// The file's type and mode.
        MODE = 1 | 2;
        /// The link count.
        NLINK = 4;
        /// The inode number.
        INO = 0x100;
        /// The size.
        SIZE = 0x200;
        /// The blocks held.
        BLOCKS = 0x400;
        /// The access time.
        ATIME = 0x20;
        /// The modification time.
        MTIME = 0x40;
        /// The status change time.
        CTIME = 0x80;
        /// Every field of `stat`.
        BASIC_STATS = 0x7ff;
        /// The creation time.
        BTIME = 0x800;
        /// The direct-I/O alignments, `dio_mem_align` and `dio_offset_align` (`STATX_DIOALIGN`).
        DIOALIGN = 0x2000;
        /// The untorn-write limits, `atomic_write_*` (`STATX_WRITE_ATOMIC`).
        WRITE_ATOMIC = 0x1_0000;
        /// The direct-I/O read alignment, `dio_read_offset_align` (`STATX_DIO_READ_ALIGN`).
        DIO_READ_ALIGN = 0x2_0000;
        /// The mount's reusable id (`STATX_MNT_ID`).
        MNT_ID = 0x1000;
        /// The mount's unique id, never reused within a boot (`STATX_MNT_ID_UNIQUE`).
        MNT_ID_UNIQUE = 0x4000;
    }
}

flag_set! {
    /// What `Fs::fallocate` does (`fallocate(2)`'s mode); empty allocates.
    #[derive(Default)]
    FallocateFlags(i32) {
        /// Keeps the file's size (`FALLOC_FL_KEEP_SIZE`).
        KEEP_SIZE = 1;
        /// Frees the range (`FALLOC_FL_PUNCH_HOLE`, with `KEEP_SIZE`).
        PUNCH_HOLE = 2;
        /// Removes the range, moving the rest of the file down (`FALLOC_FL_COLLAPSE_RANGE`).
        COLLAPSE_RANGE = 0x8;
        /// Zeroes the range (`FALLOC_FL_ZERO_RANGE`).
        ZERO_RANGE = 0x10;
        /// Inserts a hole at the range, moving the rest of the file up (`FALLOC_FL_INSERT_RANGE`).
        INSERT_RANGE = 0x20;
        /// Unshares the range's shared extents (`FALLOC_FL_UNSHARE_RANGE`).
        UNSHARE_RANGE = 0x40;
        /// Writes zeros to the device across the range, so a later write to it needs no
        /// metadata change and its sync no journal commit (`FALLOC_FL_WRITE_ZEROES`).
        WRITE_ZEROES = 0x80;
    }
}

flag_set! {
    /// How `Fs::xattr_set` writes (`fsetxattr(2)`'s flags); empty creates or replaces.
    #[derive(Default)]
    XattrFlags(i32) {
        /// Fails when the attribute exists (`XATTR_CREATE`).
        CREATE = 1;
        /// Fails when it does not (`XATTR_REPLACE`).
        REPLACE = 2;
    }
}

flag_set! {
    /// What `Fs::flock` does (`flock(2)`'s operation): one of `SHARED`, `EXCLUSIVE` and `UNLOCK`,
    /// optionally `| NONBLOCK`. It has no default, since the empty operation is no `flock` call.
    FlockOp(i32) {
        /// A shared lock (`LOCK_SH`).
        SHARED = 1;
        /// An exclusive lock (`LOCK_EX`).
        EXCLUSIVE = 2;
        /// Releases the lock (`LOCK_UN`).
        UNLOCK = 8;
        /// Fails with `EWOULDBLOCK` rather than wait (`LOCK_NB`).
        NONBLOCK = 4;
    }
}

flag_set! {
    /// How `Loader::open` loads (`dlopen(3)`'s flags). The default is `NOW | LOCAL`, what a device library
    /// loads with; `RTLD_NOLOAD` is `Loader::in_process`.
    LoadFlags(i32) {
        /// Resolves every symbol now (`RTLD_NOW`).
        NOW = 2;
        /// Resolves a function at its first call (`RTLD_LAZY`).
        LAZY = 1;
        /// Keeps the symbols out of later lookups (`RTLD_LOCAL`, zero).
        LOCAL = 0;
        /// Makes the symbols available to later loads (`RTLD_GLOBAL`).
        GLOBAL = 0x100;
        /// Never unload (`RTLD_NODELETE`).
        NODELETE = 0x1000;
        /// Prefer the library's own symbols (`RTLD_DEEPBIND`).
        DEEPBIND = 8;
    }
}

impl LoadFlags {
    /// Returns `NOW | LOCAL`: what a library is loaded with unless the caller says otherwise.
    #[must_use]
    pub const fn standard() -> Self {
        Self::NOW.union(Self::LOCAL)
    }
}

/// [`LoadFlags::standard`]: `dlopen` refuses a mode with neither `NOW` nor `LAZY`, so the empty
/// set is no default.
impl Default for LoadFlags {
    fn default() -> Self {
        Self::standard()
    }
}

/// The fields `Fs::statx` answers (`struct statx`), as far as a world's calls need them.
///
/// A plain record: a world builds one as `Statx { size, mask: StatxMask::SIZE, ..Statx::default() }`.
/// A field the answer does not hold (its bit clear in `mask`) is zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statx {
    /// The fields the answer holds.
    pub mask: StatxMask,
    /// The file's type and mode bits.
    pub mode: u16,
    /// The link count.
    pub nlink: u32,
    /// The inode number.
    pub ino: u64,
    /// The size in bytes.
    pub size: u64,
    /// The blocks held, in 512-byte units.
    pub blocks: u64,
    /// The preferred I/O size.
    pub blksize: u32,
    /// The device's major and minor numbers.
    pub dev: (u32, u32),
    /// For a device file, the major and minor numbers of the device it is (`st_rdev`).
    pub rdev: (u32, u32),
    /// The mount id asked for: the reusable one (`MNT_ID`) or the unique one (`MNT_ID_UNIQUE`).
    pub mnt_id: u64,
    /// The attributes set on the file.
    pub attributes: StatxAttributes,
    /// The attributes the filesystem reports at all: an attribute clear here is "not
    /// reported", not "not set".
    pub attributes_mask: StatxAttributes,
    /// The last access. A time outside [`WallTime`]'s range leaves `ATIME` clear in `mask`.
    pub atime: WallTime,
    /// The last modification.
    pub mtime: WallTime,
    /// The last status change.
    pub ctime: WallTime,
    /// The creation.
    pub btime: WallTime,
    /// The alignment, in bytes, a direct-I/O buffer's address needs; 0 when direct I/O is not
    /// supported on the file.
    pub dio_mem_align: u32,
    /// The alignment, in bytes, of a direct-I/O offset and length.
    pub dio_offset_align: u32,
    /// The alignment of a direct-I/O read's offset and length, where it differs from
    /// `dio_offset_align`.
    pub dio_read_offset_align: u32,
    /// The smallest untorn write, in bytes.
    pub atomic_write_unit_min: u32,
    /// The largest untorn write, in bytes.
    pub atomic_write_unit_max: u32,
    /// The largest untorn write the filesystem makes without a slower path, in bytes.
    pub atomic_write_unit_max_opt: u32,
    /// The most buffers one untorn write may take.
    pub atomic_write_segments_max: u32,
}

impl Statx {
    /// Returns the file's identity, its device packed as `st_dev` is, to compare with
    /// [`Metadata::id`](super::Metadata::id).
    #[must_use]
    pub fn id(&self) -> FileId {
        FileId::new(makedev(self.dev.0, self.dev.1), self.ino)
    }
}

/// Packs a device's major and minor numbers as `st_dev` holds them, as glibc's `makedev(3)`.
///
/// ```
/// assert_eq!(worldports::makedev(8, 1), 0x801);
/// assert_eq!(worldports::makedev(259, 0x1_0002), 0x1001_0302);
/// ```
#[must_use]
pub fn makedev(major: u32, minor: u32) -> u64 {
    let (major, minor) = (u64::from(major), u64::from(minor));
    ((major & 0xffff_f000) << 32) | ((major & 0x0fff) << 8) | ((minor & 0xffff_ff00) << 12) | (minor & 0xff)
}

/// What an open-file-description lock does (`F_OFD_SETLK`'s `l_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LockKind {
    /// A read lock (`F_RDLCK`).
    Read,
    /// A write lock (`F_WRLCK`).
    Write,
    /// No lock: a release, or a query's "nothing conflicts" (`F_UNLCK`).
    Unlocked,
}

/// A byte-range lock owned by an open file description (`F_OFD_SETLK`, `F_OFD_GETLK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OfdLock {
    /// What the lock does.
    pub kind: LockKind,
    /// The first byte.
    pub start: u64,
    /// The bytes covered; 0 is "to the end of the file, however long".
    pub len: u64,
}

impl OfdLock {
    /// Creates a read lock over `len` bytes from `start`.
    #[must_use]
    pub const fn read(start: u64, len: u64) -> Self {
        Self { kind: LockKind::Read, start, len }
    }
    /// Creates a write lock over `len` bytes from `start`.
    #[must_use]
    pub const fn write(start: u64, len: u64) -> Self {
        Self { kind: LockKind::Write, start, len }
    }
    /// Creates the release of `len` bytes from `start`.
    #[must_use]
    pub const fn unlock(start: u64, len: u64) -> Self {
        Self { kind: LockKind::Unlocked, start, len }
    }
}

/// A file handle (`name_to_handle_at(2)`'s answer): its type and its bytes, opaque to the
/// caller, reopened by `Fs::open_by_handle_at`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileHandle {
    handle_type: i32,
    bytes: Vec<u8>,
}

impl FileHandle {
    /// Creates the handle of type `handle_type` with bytes `bytes`, as the kernel gave them.
    #[must_use]
    pub const fn new(handle_type: i32, bytes: Vec<u8>) -> Self {
        Self { handle_type, bytes }
    }
    /// The handle's type.
    #[must_use]
    pub const fn handle_type(&self) -> i32 {
        self.handle_type
    }
    /// The handle's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}
