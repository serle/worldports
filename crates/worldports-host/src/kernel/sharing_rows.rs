//! `Kernel`'s rows for the fence objects devices share: dma-buf, sync-file and DRM syncobj
//! requests.

/// Expands to `Kernel`'s rows for dma-buf, sync-file and DRM syncobj requests.
macro_rules! sharing_rows {
    () => {
        /// `ioctl(DMA_BUF_IOCTL_SYNC)`: the start (or, with `end`, the end) of CPU `access`, the
        /// kernel's read and write bits.
        ///
        /// # Safety
        ///
        /// `buf` is a dma-buf: another driver would read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn dma_buf_sync(&self, buf: BorrowedFd<'_>, access: u32, end: bool) -> io::Result<()> {
            admit!(self, DmaBufSync);
            // SAFETY: the caller's contract, which is `raw::dma_buf_sync`'s.
            unsafe { raw::dma_buf_sync(buf, access, end) }
        }
        /// `ioctl(DMA_BUF_IOCTL_EXPORT_SYNC_FILE)`: a sync file of the fences `access` waits for.
        ///
        /// # Safety
        ///
        /// As [`dma_buf_sync`](Self::dma_buf_sync).
        #[inline]
        #[track_caller]
        unsafe fn dma_buf_export_sync_file(&self, buf: BorrowedFd<'_>, access: u32) -> io::Result<OwnedFd> {
            admit!(self, DmaBufExportSyncFile);
            // SAFETY: the caller's contract, which is `raw::dma_buf_export_sync_file`'s.
            unsafe { raw::dma_buf_export_sync_file(buf, access) }
        }
        /// `ioctl(DMA_BUF_IOCTL_IMPORT_SYNC_FILE)`: `file`'s fences added as `access` work.
        ///
        /// # Safety
        ///
        /// As [`dma_buf_sync`](Self::dma_buf_sync).
        #[inline]
        #[track_caller]
        unsafe fn dma_buf_import_sync_file(&self, buf: BorrowedFd<'_>, file: BorrowedFd<'_>, access: u32) -> io::Result<()> {
            admit!(self, DmaBufImportSyncFile);
            // SAFETY: the caller's contract, which is `raw::dma_buf_import_sync_file`'s.
            unsafe { raw::dma_buf_import_sync_file(buf, file, access) }
        }
        /// `ioctl(SYNC_IOC_MERGE)` of `a` and `b`, named `name`.
        ///
        /// # Safety
        ///
        /// `a` is a sync file: another driver would read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn sync_file_merge(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>, name: &CStr) -> io::Result<OwnedFd> {
            admit!(self, SyncFileMerge);
            // SAFETY: the caller's contract, which is `raw::sync_file_merge`'s.
            unsafe { raw::sync_file_merge(a, b, name) }
        }
        /// `ioctl(SYNC_IOC_FILE_INFO)`: the name, status and fence count.
        ///
        /// # Safety
        ///
        /// `file` is a sync file: another driver would read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn sync_file_info(&self, file: BorrowedFd<'_>) -> io::Result<(String, i32, u32)> {
            admit!(self, SyncFileInfo);
            // SAFETY: the caller's contract, which is `raw::sync_file_info`'s.
            unsafe { raw::sync_file_info(file) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_CREATE)`: a new handle in `dev`.
        ///
        /// # Safety
        ///
        /// `dev` is a DRM device file: another driver would read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn syncobj_create(&self, dev: BorrowedFd<'_>, signalled: bool) -> io::Result<u32> {
            admit!(self, SyncobjCreate);
            // SAFETY: the caller's contract, which is `raw::syncobj_create`'s.
            unsafe { raw::syncobj_create(dev, signalled) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_DESTROY)` of `handle`.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_destroy(&self, dev: BorrowedFd<'_>, handle: u32) -> io::Result<()> {
            admit!(self, SyncobjDestroy);
            // SAFETY: the caller's contract, which is `raw::syncobj_destroy`'s.
            unsafe { raw::syncobj_destroy(dev, handle) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD)`: the syncobj's descriptor, or with `sync_file`
        /// a sync file of its fence at `point`.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_handle_to_fd(&self, dev: BorrowedFd<'_>, handle: u32, sync_file: bool, point: u64) -> io::Result<OwnedFd> {
            admit!(self, SyncobjHandleToFd);
            // SAFETY: the caller's contract, which is `raw::syncobj_handle_to_fd`'s.
            unsafe { raw::syncobj_handle_to_fd(dev, handle, sync_file, point) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE)`: a syncobj's descriptor as a new handle
        /// (`into` `None`), or a sync file set as `into`'s fence at `point`.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_fd_to_handle(&self, dev: BorrowedFd<'_>, fd: BorrowedFd<'_>, into: Option<u32>, point: u64) -> io::Result<u32> {
            admit!(self, SyncobjFdToHandle);
            // SAFETY: the caller's contract, which is `raw::syncobj_fd_to_handle`'s.
            unsafe { raw::syncobj_fd_to_handle(dev, fd, into, point) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL)` of `handle` at `point`.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_timeline_signal(&self, dev: BorrowedFd<'_>, handle: u32, point: u64) -> io::Result<()> {
            admit!(self, SyncobjTimelineSignal);
            // SAFETY: the caller's contract, which is `raw::syncobj_timeline_signal`'s.
            unsafe { raw::syncobj_timeline_signal(dev, handle, point) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_QUERY)`: `handle`'s last signalled point.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_query(&self, dev: BorrowedFd<'_>, handle: u32) -> io::Result<u64> {
            admit!(self, SyncobjQuery);
            // SAFETY: the caller's contract, which is `raw::syncobj_query`'s.
            unsafe { raw::syncobj_query(dev, handle) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT)` for `handle` at `point` until the absolute
        /// `CLOCK_MONOTONIC` time `until_nsec`, its submission waited for too.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_timeline_wait(&self, dev: BorrowedFd<'_>, handle: u32, point: u64, until_nsec: i64) -> io::Result<()> {
            admit!(self, SyncobjTimelineWait);
            // SAFETY: the caller's contract, which is `raw::syncobj_timeline_wait`'s.
            unsafe { raw::syncobj_timeline_wait(dev, handle, point, until_nsec) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_EVENTFD)`: adds one to `eventfd` once `handle` has signalled
        /// `point`.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_eventfd(&self, dev: BorrowedFd<'_>, handle: u32, point: u64, eventfd: BorrowedFd<'_>) -> io::Result<()> {
            admit!(self, SyncobjEventfd);
            // SAFETY: the caller's contract, which is `raw::syncobj_eventfd`'s.
            unsafe { raw::syncobj_eventfd(dev, handle, point, eventfd) }
        }
        /// `ioctl(DRM_IOCTL_SYNCOBJ_TRANSFER)` of `src`'s `src_point` to `dst`'s `dst_point`.
        ///
        /// # Safety
        ///
        /// As [`syncobj_create`](Self::syncobj_create).
        #[inline]
        #[track_caller]
        unsafe fn syncobj_transfer(&self, dev: BorrowedFd<'_>, dst: u32, dst_point: u64, src: u32, src_point: u64) -> io::Result<()> {
            admit!(self, SyncobjTransfer);
            // SAFETY: the caller's contract, which is `raw::syncobj_transfer`'s.
            unsafe { raw::syncobj_transfer(dev, dst, dst_point, src, src_point) }
        }
    };
}

pub(super) use sharing_rows;
