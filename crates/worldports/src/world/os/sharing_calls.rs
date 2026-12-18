//! `Os`'s calls on the kernel objects devices share: dma-bufs, sync files and DRM syncobjs.

/// Expands to `Os`'s calls on dma-bufs, sync files and DRM syncobjs.
macro_rules! sharing_calls {
    () => {
        fallible! {
            // ------------------------------------------------------------------ dma-bufs

            /// Starts CPU `access` to a mapping of `buf` (`DMA_BUF_IOCTL_SYNC`,
            /// `DMA_BUF_SYNC_START`): the exporter makes the CPU's view coherent, waiting for the
            /// devices' writes. [`CpuAccess`] brackets a start and its end.
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not a dma-buf; as `DMA_BUF_IOCTL_SYNC`:
            /// `EINTR` when a signal arrives while it waits for a device, the start not made.
            fn dma_buf_sync_start<K>(&self, buf: &DmaBuf<Self::Fd, K>, access: SyncAccess) -> io::Result<()>;
            /// Ends CPU `access` to a mapping of `buf` (`DMA_BUF_IOCTL_SYNC`, `DMA_BUF_SYNC_END`),
            /// handing the bytes back to the devices.
            ///
            /// # Errors
            /// As [`Os::dma_buf_sync_start`].
            fn dma_buf_sync_end<K>(&self, buf: &DmaBuf<Self::Fd, K>, access: SyncAccess) -> io::Result<()>;
            /// Returns a sync file of the fences `access` to `buf` must wait for
            /// (`DMA_BUF_IOCTL_EXPORT_SYNC_FILE`): the writers' for `Read`, every reader's and
            /// writer's for `Write`. Close-on-exec. A buffer with no fence answers a sync file
            /// already signalled.
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not a dma-buf; as
            /// `DMA_BUF_IOCTL_EXPORT_SYNC_FILE`: `EMFILE` past `RLIMIT_NOFILE`.
            fn dma_buf_export_sync_file<K>(&self, buf: &DmaBuf<Self::Fd, K>, access: SyncAccess) -> io::Result<SyncFile<Self::Fd>>;
            /// Adds the fences of `file` to `buf` as work doing `access` to it
            /// (`DMA_BUF_IOCTL_IMPORT_SYNC_FILE`): a later importer or CPU access waits for them.
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not a dma-buf; as
            /// `DMA_BUF_IOCTL_IMPORT_SYNC_FILE`.
            fn dma_buf_import_sync_file<K>(&self, buf: &DmaBuf<Self::Fd, K>, file: &SyncFile<Self::Fd>, access: SyncAccess) -> io::Result<()>;
            /// Returns what the kernel reports of `buf`: its size, exporter, name and inode
            /// (`/proc/thread-self/fdinfo`).
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not a dma-buf; as `open(2)` and `read(2)`
            /// of the descriptor's `fdinfo`; `InvalidData` for a report without the dma-buf lines.
            fn dma_buf_info<K>(&self, buf: &DmaBuf<Self::Fd, K>) -> io::Result<DmaBufInfo>;
            /// Returns what `fd` is: a dma-buf, a sync file, a memfd with its seals, a device node
            /// with its path, or something else by the kernel's name for it (`fstatfs(2)`, then
            /// `readlink(2)` of `/proc/thread-self/fd/<fd>`, then `F_GET_SEALS` or `statx(2)`). A
            /// memfd is a shmem or hugetlbfs file the kernel names `/memfd:`.
            ///
            /// # Errors
            /// As `fstatfs(2)`, `readlink(2)` (`NotFound` where `/proc` is not mounted,
            /// `ENAMETOOLONG` for a name past `PATH_MAX`), `fcntl(2)` and `statx(2)`.
            fn descriptor_kind(&self, fd: &impl AsDescriptor<Self>) -> io::Result<DescriptorKind>;

            // ------------------------------------------------------------------ sync files

            /// Returns a new sync file, named `name`, holding the fences of `a` and of `b`
            /// (`SYNC_IOC_MERGE`): signalled once both are. Close-on-exec.
            ///
            /// # Errors
            /// As `SYNC_IOC_MERGE`: `EMFILE` past `RLIMIT_NOFILE`, `ENOMEM`.
            fn sync_file_merge(&self, a: &SyncFile<Self::Fd>, b: &SyncFile<Self::Fd>, name: &CStr) -> io::Result<SyncFile<Self::Fd>>;
            /// Returns where `file`'s fences stand (`SYNC_IOC_FILE_INFO`).
            ///
            /// # Errors
            /// As `SYNC_IOC_FILE_INFO`.
            fn sync_file_info(&self, file: &SyncFile<Self::Fd>) -> io::Result<SyncFileInfo>;

            // ------------------------------------------------------------------ DRM syncobjs

            /// Makes a syncobj in a file of its own on the DRM render node `node`
            /// (`/dev/dri/renderD128`; `DRM_IOCTL_SYNCOBJ_CREATE`), signalled at point 0 when
            /// `signalled`.
            ///
            /// # Errors
            /// `InvalidInput` for a node that is not a DRM device; as `open(2)`; `EOPNOTSUPP` from
            /// a driver without syncobjs.
            fn syncobj_create(&self, node: &Path, signalled: bool) -> io::Result<Syncobj<Self::Fd>>;
            /// Takes in a syncobj from its descriptor `fd` (a library's export, or one another
            /// process sent), in a file of its own on `node` (`DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE`).
            /// The descriptor may be closed after.
            ///
            /// # Errors
            /// As [`Os::syncobj_create`]; `EINVAL` for a descriptor that is no syncobj.
            fn syncobj_import(&self, node: &Path, fd: &impl AsDescriptor<Self>) -> io::Result<Syncobj<Self::Fd>>;
            /// Returns a descriptor of `obj` (`DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD`), close-on-exec:
            /// what a library's import of an external semaphore, or another process, takes.
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD`: `EMFILE` past `RLIMIT_NOFILE`.
            fn syncobj_export(&self, obj: &Syncobj<Self::Fd>) -> io::Result<OpaqueFd<Self::Fd>>;
            /// Signals `obj` at `point` (`DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL`), at once, from the
            /// CPU. Point 0 replaces a binary syncobj's fence with a signalled one. A timeline
            /// only grows: a point at or below the last signalled is refused before the call,
            /// though the kernel would take it. The check is a query, then the signal: against
            /// another signaller of the same syncobj it is best-effort, not a guarantee.
            ///
            /// # Errors
            /// `InvalidInput` for a point at or below the last signalled; as
            /// `DRM_IOCTL_SYNCOBJ_QUERY` and `DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL`.
            fn syncobj_signal(&self, obj: &Syncobj<Self::Fd>, point: u64) -> io::Result<()>;
            /// Returns the last point of `obj`'s timeline that has signalled
            /// (`DRM_IOCTL_SYNCOBJ_QUERY`).
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_QUERY`.
            fn syncobj_query(&self, obj: &Syncobj<Self::Fd>) -> io::Result<u64>;
            /// Returns whether `obj` has signalled `point`, without waiting
            /// (`DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT` with a timeout already passed). A point not yet
            /// submitted has not signalled.
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`.
            fn syncobj_wait(&self, obj: &Syncobj<Self::Fd>, point: u64) -> io::Result<bool>;
            /// Waits until `obj` has signalled `point`, `Ok(Some(()))`, or the world's clock
            /// reaches `deadline`, `Ok(None)`: a point not yet submitted is waited for too
            /// (`DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT`).
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`: `EINTR` when a signal arrives first.
            fn syncobj_wait_by(&self, obj: &Syncobj<Self::Fd>, point: u64, deadline: Timestamp) -> io::Result<Option<()>>;
            /// Adds one to `eventfd` once `obj` has signalled `point`, at once when it already has
            /// (`DRM_IOCTL_SYNCOBJ_EVENTFD`): a point as a descriptor to poll, which needs no
            /// sync file and so may name a point not yet submitted. Each call arms one signal; the
            /// kernel holds its own reference to the eventfd, so the program may close its own.
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_EVENTFD`: `EINVAL` for a descriptor that is no eventfd.
            fn syncobj_eventfd(&self, obj: &Syncobj<Self::Fd>, point: u64, eventfd: &impl AsDescriptor<Self>) -> io::Result<()>;
            /// Makes `dst`'s point `dst_point` signal when `src`'s `src_point` does
            /// (`DRM_IOCTL_SYNCOBJ_TRANSFER`): a fence moved from one timeline to another, or to
            /// a binary syncobj (`dst_point` 0).
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_TRANSFER`: `EINVAL` when `src_point` has no fence yet.
            fn syncobj_transfer(&self, dst: &Syncobj<Self::Fd>, dst_point: u64, src: &Syncobj<Self::Fd>, src_point: u64) -> io::Result<()>;
            /// Returns a sync file of `obj`'s fence at `point`
            /// (`DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD` with `EXPORT_SYNC_FILE`), close-on-exec: what a
            /// dma-buf, a display or another process takes.
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD`: `EINVAL` when `point` has no fence yet.
            fn syncobj_export_sync_file(&self, obj: &Syncobj<Self::Fd>, point: u64) -> io::Result<SyncFile<Self::Fd>>;
            /// Sets `obj`'s `point` to the fences of `file` (`DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE`
            /// with `IMPORT_SYNC_FILE`).
            ///
            /// # Errors
            /// As `DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE`.
            fn syncobj_import_sync_file(&self, obj: &Syncobj<Self::Fd>, file: &SyncFile<Self::Fd>, point: u64) -> io::Result<()>;
        }
    };
}

pub(super) use sharing_calls;
