//! The values of the files part's storage calls: per-call I/O flags, rename and writeback flags,
//! a file's attribute flags and times, and its encryption policy and key status.

use crate::WallTime;

use super::flags::flag_set;

flag_set! {
    /// How one positional read or write behaves (`preadv2(2)`'s and `pwritev2(2)`'s `RWF_*`).
    #[derive(Default)]
    RwFlags(i32) {
        /// The write is answered once its data is durable, as if the file were opened `O_DSYNC`
        /// (`RWF_DSYNC`).
        DSYNC = 2;
        /// A read answers `Ok(None)` rather than wait for data not in the page cache
        /// (`RWF_NOWAIT`).
        NOWAIT = 8;
        /// The write lands whole or not at all across a crash; its length must be within the
        /// file's atomic write unit (`RWF_ATOMIC`).
        ATOMIC = 0x40;
    }
}

flag_set! {
    /// How `Fs::rename_at` renames (`renameat2(2)`'s flags); empty replaces the target.
    #[derive(Default)]
    RenameFlags(u32) {
        /// Fails with `AlreadyExists` when the target exists (`RENAME_NOREPLACE`).
        NOREPLACE = 1;
        /// Swaps the two names, both of which must exist (`RENAME_EXCHANGE`).
        EXCHANGE = 2;
    }
}

flag_set! {
    /// What `Fs::sync_file_range` does (`sync_file_range(2)`'s flags).
    #[derive(Default)]
    SyncRangeFlags(u32) {
        /// Waits for writeback already under way in the range (`SYNC_FILE_RANGE_WAIT_BEFORE`).
        WAIT_BEFORE = 1;
        /// Starts writeback of the range's dirty pages (`SYNC_FILE_RANGE_WRITE`).
        WRITE = 2;
        /// Waits for the range's writeback to finish (`SYNC_FILE_RANGE_WAIT_AFTER`).
        WAIT_AFTER = 4;
    }
}

flag_set! {
    /// A file's attributes as `statx(2)` reports them (`STATX_ATTR_*`), in `Statx::attributes`
    /// and, for the ones the filesystem reports at all, `Statx::attributes_mask`.
    #[derive(Default)]
    StatxAttributes(u64) {
        /// The filesystem compresses the file (`STATX_ATTR_COMPRESSED`).
        COMPRESSED = 0x4;
        /// The file cannot be changed, renamed or linked to (`STATX_ATTR_IMMUTABLE`).
        IMMUTABLE = 0x10;
        /// The file can only be appended to (`STATX_ATTR_APPEND`).
        APPEND = 0x20;
        /// Backup tools skip the file (`STATX_ATTR_NODUMP`).
        NODUMP = 0x40;
        /// The file is encrypted (`STATX_ATTR_ENCRYPTED`).
        ENCRYPTED = 0x800;
        /// The file's contents are protected by fs-verity (`STATX_ATTR_VERITY`).
        VERITY = 0x10_0000;
        /// The file is in DAX state: its pages map the device directly (`STATX_ATTR_DAX`).
        DAX = 0x20_0000;
        /// The file takes untorn writes (`STATX_ATTR_WRITE_ATOMIC`).
        WRITE_ATOMIC = 0x40_0000;
    }
}

flag_set! {
    /// A file's inode flags (`FS_IOC_GETFLAGS`, `chattr(1)`'s letters); an unnamed bit is kept.
    #[derive(Default)]
    FileFlags(u32) {
        /// Compressed by the filesystem (`FS_COMPR_FL`, `c`).
        COMPRESSED = 0x4;
        /// Its writes are synchronous (`FS_SYNC_FL`, `S`).
        SYNC = 0x8;
        /// Cannot be changed (`FS_IMMUTABLE_FL`, `i`).
        IMMUTABLE = 0x10;
        /// Append only (`FS_APPEND_FL`, `a`).
        APPEND = 0x20;
        /// Skipped by backups (`FS_NODUMP_FL`, `d`).
        NODUMP = 0x40;
        /// Its access time is not updated (`FS_NOATIME_FL`, `A`).
        NOATIME = 0x80;
        /// Encrypted (`FS_ENCRYPT_FL`, `E`).
        ENCRYPTED = 0x800;
        /// Its data goes through the journal (`FS_JOURNAL_DATA_FL`, `j`).
        JOURNAL_DATA = 0x4000;
        /// A directory whose changes are synchronous (`FS_DIRSYNC_FL`, `D`).
        DIRSYNC = 0x1_0000;
        /// Mapped by extents (`FS_EXTENT_FL`, `e`).
        EXTENTS = 0x8_0000;
        /// Protected by fs-verity (`FS_VERITY_FL`, `V`).
        VERITY = 0x10_0000;
        /// Not copy-on-write (`FS_NOCOW_FL`, `C`).
        NOCOW = 0x80_0000;
        /// In DAX state (`FS_DAX_FL`, `x`).
        DAX = 0x200_0000;
        /// Its data is held in the inode (`FS_INLINE_DATA_FL`, `N`).
        INLINE_DATA = 0x1000_0000;
        /// A directory whose new entries inherit its project (`FS_PROJINHERIT_FL`, `P`).
        PROJINHERIT = 0x2000_0000;
        /// A directory whose names compare without case (`FS_CASEFOLD_FL`, `F`).
        CASEFOLD = 0x4000_0000;
    }
}

/// One of a file's times as `Fs::set_times` sets it (`utimensat(2)`'s `timespec`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileTime {
    /// The kernel's current time (`UTIME_NOW`).
    Now,
    /// Left as it is (`UTIME_OMIT`).
    #[default]
    Omit,
    /// This calendar time.
    At(WallTime),
}

/// The access and modification times `Fs::set_times` sets, named after std's `FileTimes`.
///
/// ```
/// use worldports::{FileTime, FileTimes, WallTime};
///
/// assert_eq!(FileTimes::NOW, FileTimes { accessed: FileTime::Now, modified: FileTime::Now });
/// let stamped = FileTimes::default().set_modified(FileTime::At(WallTime::EPOCH));
/// assert_eq!(stamped.accessed, FileTime::Omit);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FileTimes {
    /// The access time.
    pub accessed: FileTime,
    /// The modification time.
    pub modified: FileTime,
}

impl FileTimes {
    /// Both times set to the kernel's current time.
    pub const NOW: Self = Self {
        accessed: FileTime::Now,
        modified: FileTime::Now,
    };

    /// Returns these times with the access time `t`.
    #[must_use]
    pub const fn set_accessed(self, t: FileTime) -> Self {
        Self { accessed: t, ..self }
    }

    /// Returns these times with the modification time `t`.
    #[must_use]
    pub const fn set_modified(self, t: FileTime) -> Self {
        Self { modified: t, ..self }
    }
}

/// The master key an encryption policy names: a version 1 policy's descriptor or a version 2
/// policy's identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncryptionKey {
    /// A version 1 policy's 8-byte key descriptor.
    Descriptor([u8; 8]),
    /// A version 2 policy's 16-byte key identifier.
    Identifier([u8; 16]),
}

/// A directory's or file's encryption policy (`FS_IOC_GET_ENCRYPTION_POLICY_EX`); its version
/// is its key's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncryptionPolicy {
    /// The contents' encryption mode (`FSCRYPT_MODE_*`).
    pub contents_mode: u8,
    /// The names' encryption mode (`FSCRYPT_MODE_*`).
    pub filenames_mode: u8,
    /// The policy's flags (`FSCRYPT_POLICY_FLAG_*`).
    pub flags: u8,
    /// The master key it names.
    pub key: EncryptionKey,
}

/// Whether a policy's master key is in the filesystem (`FS_IOC_GET_ENCRYPTION_KEY_STATUS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyStatus {
    /// Not added.
    Absent,
    /// Added, and the files it unlocks can be read.
    Present {
        /// Whether this user added it.
        added_by_self: bool,
        /// How many users have added it (a version 2 key; 0 for a version 1 key).
        users: u32,
    },
    /// Removed, with files still open that it unlocked.
    IncompletelyRemoved,
}
