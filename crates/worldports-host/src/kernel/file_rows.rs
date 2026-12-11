//! `Kernel`'s rows for the files part's storage calls.

/// Expands to `Kernel`'s rows for the files part's storage calls: positional I/O, `statx`,
/// `fallocate`, `renameat2`, the inode and encryption `ioctl` reads, `futimens`,
/// `sync_file_range`, `fsync` and `fdatasync`.
macro_rules! file_rows {
    () => {
        /// `pread(2)`: the bytes read.
        #[inline]
        #[track_caller]
        fn pread(&self, fd: BorrowedFd<'_>, buf: &mut [u8], at: u64) -> io::Result<usize> {
            admit!(self, Pread);
            raw_storage::pread(fd, buf, at)
        }
        /// `pwrite(2)`: the bytes written.
        #[inline]
        #[track_caller]
        fn pwrite(&self, fd: BorrowedFd<'_>, buf: &[u8], at: u64) -> io::Result<usize> {
            admit!(self, Pwrite);
            raw_storage::pwrite(fd, buf, at)
        }
        /// `preadv2(2)` at `at`, or (`None`, offset -1) the file's position: the bytes read.
        /// `RwFlags::NOWAIT` with nothing to read at once answers `EAGAIN`.
        #[inline]
        #[track_caller]
        fn preadv2(&self, fd: BorrowedFd<'_>, bufs: &mut [IoSliceMut<'_>], at: Option<u64>, flags: RwFlags) -> io::Result<usize> {
            admit!(self, Preadv2);
            raw_storage::preadv2(fd, bufs, at, flags.bits())
        }
        /// `pwritev2(2)` at `at`, or (`None`, offset -1) the file's position: the bytes written.
        /// `RwFlags::NOWAIT` on a full pipe answers `EAGAIN`.
        #[inline]
        #[track_caller]
        fn pwritev2(&self, fd: BorrowedFd<'_>, bufs: &[IoSlice<'_>], at: Option<u64>, flags: RwFlags) -> io::Result<usize> {
            admit!(self, Pwritev2);
            raw_storage::pwritev2(fd, bufs, at, flags.bits())
        }
        /// `statx(2)` of `fd` itself (`AT_EMPTY_PATH`).
        #[inline]
        #[track_caller]
        fn statx(&self, fd: BorrowedFd<'_>, mask: StatxMask) -> io::Result<Statx> {
            admit!(self, Statx);
            raw_fs::statx(fd, mask)
        }
        /// `fallocate(2)`.
        #[inline]
        #[track_caller]
        fn fallocate(&self, fd: BorrowedFd<'_>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
            admit!(self, Fallocate);
            raw_fs::fallocate(fd, mode.bits(), at, len)
        }
        /// `renameat2(2)`.
        #[inline]
        #[track_caller]
        fn renameat2(&self, from_dir: BorrowedFd<'_>, from: &Path, to_dir: BorrowedFd<'_>, to: &Path, flags: RenameFlags) -> io::Result<()> {
            admit!(self, Renameat2);
            raw_storage::renameat2(from_dir, from, to_dir, to, flags.bits())
        }
        /// `ioctl(2)` `FS_IOC_GETFLAGS`: the inode flags.
        #[inline]
        #[track_caller]
        fn ioctl_getflags(&self, fd: BorrowedFd<'_>) -> io::Result<FileFlags> {
            admit!(self, IoctlGetflags);
            raw_storage::get_flags(fd).map(FileFlags::from_bits_retain)
        }
        /// `ioctl(2)` `FS_IOC_GET_ENCRYPTION_POLICY_EX`: `None` when not encrypted.
        #[inline]
        #[track_caller]
        fn ioctl_get_encryption_policy(&self, fd: BorrowedFd<'_>) -> io::Result<Option<EncryptionPolicy>> {
            admit!(self, IoctlGetEncryptionPolicy);
            raw_storage::encryption_policy(fd)
        }
        /// `ioctl(2)` `FS_IOC_GET_ENCRYPTION_KEY_STATUS` of the key `key` names.
        #[inline]
        #[track_caller]
        fn ioctl_get_encryption_key_status(&self, fd: BorrowedFd<'_>, key: &EncryptionKey) -> io::Result<KeyStatus> {
            admit!(self, IoctlGetEncryptionKeyStatus);
            raw_storage::key_status(fd, key)
        }
        /// `utimensat(2)` of the descriptor itself (`futimens`).
        #[inline]
        #[track_caller]
        fn utimensat(&self, fd: BorrowedFd<'_>, times: FileTimes) -> io::Result<()> {
            admit!(self, Utimensat);
            raw_storage::futimens(fd, times)
        }
        /// `sync_file_range(2)`.
        #[inline]
        #[track_caller]
        fn sync_file_range(&self, fd: BorrowedFd<'_>, at: u64, len: u64, flags: SyncRangeFlags) -> io::Result<()> {
            admit!(self, SyncFileRange);
            raw_storage::sync_file_range(fd, at, len, flags.bits())
        }
        /// `fsync(2)`.
        #[inline]
        #[track_caller]
        fn fsync(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
            admit!(self, Fsync);
            raw_fs::sync(fd, false)
        }
        /// `fdatasync(2)`.
        #[inline]
        #[track_caller]
        fn fdatasync(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
            admit!(self, Fdatasync);
            raw_fs::sync(fd, true)
        }
    };
}

pub(super) use file_rows;
