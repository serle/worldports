//! `Tracing`'s methods for what devices share: a network queue's bindings, a dma-buf's requests,
//! a sync file's and a DRM syncobj's fences, each filed and then passed on to `Linux`.

/// Expands to `Tracing`'s sharing methods, as items of its `Kernel` implementation.
macro_rules! sharing_overrides {
    () => {
        unsafe fn devmem_bind_rx(&self, ifindex: u32, queues: &[u32], dmabuf: BorrowedFd<'_>) -> io::Result<(u32, OwnedFd)> {
            self.call(RawCall::DevmemBindRx)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.devmem_bind_rx(ifindex, queues, dmabuf) }
        }
        fn devmem_bind_tx(&self, ifindex: u32, dmabuf: BorrowedFd<'_>) -> io::Result<(u32, OwnedFd)> {
            self.call(RawCall::DevmemBindTx)?;
            Linux.devmem_bind_tx(ifindex, dmabuf)
        }
        unsafe fn send_devmem(&self, fd: BorrowedFd<'_>, binding: u32, range: Range<u64>) -> io::Result<usize> {
            self.call(RawCall::SendDevmem)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.send_devmem(fd, binding, range) }
        }
        fn recv_devmem(&self, fd: BorrowedFd<'_>, buf: &mut [u8], fragments: &mut Vec<DevmemFragment>) -> io::Result<usize> {
            self.call(RawCall::RecvDevmem)?;
            Linux.recv_devmem(fd, buf, fragments)
        }
        unsafe fn devmem_dontneed(&self, fd: BorrowedFd<'_>, tokens: &[DevmemTokens]) -> io::Result<usize> {
            self.call(RawCall::DevmemDontneed)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.devmem_dontneed(fd, tokens) }
        }
        unsafe fn io_uring_register_zcrx(&self, ring: BorrowedFd<'_>, req: ZcrxRequest) -> io::Result<ZcrxRegistered> {
            self.call(RawCall::IoUringRegisterZcrx)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.io_uring_register_zcrx(ring, req) }
        }
        fn readlinkat(&self, dir: Option<BorrowedFd<'_>>, path: &Path) -> io::Result<PathBuf> {
            self.call(RawCall::Readlinkat)?;
            Linux.readlinkat(dir, path)
        }
        fn netdev_queue_get(&self, ifindex: u32, queue: u32, kind: QueueType) -> io::Result<QueueBindings> {
            self.call(RawCall::NetdevQueueGet)?;
            Linux.netdev_queue_get(ifindex, queue, kind)
        }
        fn netdev_queues(&self, ifindex: u32) -> io::Result<Vec<NetdevQueue>> {
            self.call(RawCall::NetdevQueues)?;
            Linux.netdev_queues(ifindex)
        }
        fn xdp_features(&self, ifindex: u32) -> io::Result<worldports::XdpCaps> {
            self.call(RawCall::XdpFeaturesGet)?;
            Linux.xdp_features(ifindex)
        }
        fn ethtool_rings(&self, ifname: &str) -> io::Result<worldports::EthtoolRings> {
            self.call(RawCall::EthtoolRingsGet)?;
            Linux.ethtool_rings(ifname)
        }
        fn ethtool_features(&self, ifname: &str) -> io::Result<Vec<worldports::EthtoolFeature>> {
            self.call(RawCall::EthtoolFeaturesGet)?;
            Linux.ethtool_features(ifname)
        }
        fn devlink_ports(&self) -> io::Result<Vec<worldports::DevlinkPort>> {
            self.call(RawCall::DevlinkPorts)?;
            Linux.devlink_ports()
        }
        fn devlink_eswitch_mode(&self, handle: &worldports::DevlinkHandle) -> io::Result<worldports::EswitchMode> {
            self.call(RawCall::DevlinkEswitchMode)?;
            Linux.devlink_eswitch_mode(handle)
        }
        fn devlink_info(&self, handle: &worldports::DevlinkHandle) -> io::Result<worldports::DevlinkInfo> {
            self.call(RawCall::DevlinkInfoGet)?;
            Linux.devlink_info(handle)
        }
        unsafe fn dma_buf_sync(&self, buf: BorrowedFd<'_>, access: u32, end: bool) -> io::Result<()> {
            self.call(RawCall::DmaBufSync)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dma_buf_sync(buf, access, end) }
        }
        unsafe fn dma_buf_export_sync_file(&self, buf: BorrowedFd<'_>, access: u32) -> io::Result<OwnedFd> {
            self.call(RawCall::DmaBufExportSyncFile)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dma_buf_export_sync_file(buf, access) }
        }
        unsafe fn dma_buf_import_sync_file(&self, buf: BorrowedFd<'_>, file: BorrowedFd<'_>, access: u32) -> io::Result<()> {
            self.call(RawCall::DmaBufImportSyncFile)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dma_buf_import_sync_file(buf, file, access) }
        }
        unsafe fn sync_file_merge(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>, name: &CStr) -> io::Result<OwnedFd> {
            self.call(RawCall::SyncFileMerge)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.sync_file_merge(a, b, name) }
        }
        unsafe fn sync_file_info(&self, file: BorrowedFd<'_>) -> io::Result<(String, i32, u32)> {
            self.call(RawCall::SyncFileInfo)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.sync_file_info(file) }
        }
        unsafe fn syncobj_create(&self, dev: BorrowedFd<'_>, signalled: bool) -> io::Result<u32> {
            self.call(RawCall::SyncobjCreate)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_create(dev, signalled) }
        }
        unsafe fn syncobj_destroy(&self, dev: BorrowedFd<'_>, handle: u32) -> io::Result<()> {
            self.call(RawCall::SyncobjDestroy)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_destroy(dev, handle) }
        }
        unsafe fn syncobj_handle_to_fd(&self, dev: BorrowedFd<'_>, handle: u32, sync_file: bool, point: u64) -> io::Result<OwnedFd> {
            self.call(RawCall::SyncobjHandleToFd)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_handle_to_fd(dev, handle, sync_file, point) }
        }
        unsafe fn syncobj_fd_to_handle(&self, dev: BorrowedFd<'_>, fd: BorrowedFd<'_>, into: Option<u32>, point: u64) -> io::Result<u32> {
            self.call(RawCall::SyncobjFdToHandle)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_fd_to_handle(dev, fd, into, point) }
        }
        unsafe fn syncobj_timeline_signal(&self, dev: BorrowedFd<'_>, handle: u32, point: u64) -> io::Result<()> {
            self.call(RawCall::SyncobjTimelineSignal)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_timeline_signal(dev, handle, point) }
        }
        unsafe fn syncobj_query(&self, dev: BorrowedFd<'_>, handle: u32) -> io::Result<u64> {
            self.call(RawCall::SyncobjQuery)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_query(dev, handle) }
        }
        unsafe fn syncobj_timeline_wait(&self, dev: BorrowedFd<'_>, handle: u32, point: u64, until_nsec: i64) -> io::Result<()> {
            self.call(RawCall::SyncobjTimelineWait)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_timeline_wait(dev, handle, point, until_nsec) }
        }
        unsafe fn syncobj_eventfd(&self, dev: BorrowedFd<'_>, handle: u32, point: u64, eventfd: BorrowedFd<'_>) -> io::Result<()> {
            self.call(RawCall::SyncobjEventfd)?;
            // SAFETY: the caller's contract, passed on.
            unsafe { Linux.syncobj_eventfd(dev, handle, point, eventfd) }
        }
        unsafe fn syncobj_transfer(&self, dev: BorrowedFd<'_>, dst: u32, dst_point: u64, src: u32, src_point: u64) -> io::Result<()> {
            self.call(RawCall::SyncobjTransfer)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.syncobj_transfer(dev, dst, dst_point, src, src_point) }
        }
    };
}

pub(super) use sharing_overrides;
