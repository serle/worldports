//! `Tracing`'s methods for a device handed to user space: VFIO's and DFL's typed requests, each
//! filed and then passed on to `Linux`.

/// Expands to `Tracing`'s VFIO and DFL methods, as items of its `Kernel` implementation.
macro_rules! vfio_overrides {
    () => {
        unsafe fn vfio_map_dma(&self, container: BorrowedFd<'_>, vaddr: usize, size: u64, iova: u64, flags: VfioDmaFlags) -> io::Result<()> {
            self.call(RawCall::VfioMapDma)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_map_dma(container, vaddr, size, iova, flags) }
        }
        unsafe fn vfio_unmap_dma(&self, container: BorrowedFd<'_>, iova: u64, size: u64) -> io::Result<u64> {
            self.call(RawCall::VfioUnmapDma)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_unmap_dma(container, iova, size) }
        }
        unsafe fn iommufd_map_file(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, file: BorrowedFd<'_>, start: u64, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
            self.call(RawCall::IommufdMapFile)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.iommufd_map_file(iommufd, ioas_id, file, start, length, iova, flags) }
        }
        unsafe fn vfio_device_dma_buf(&self, device: BorrowedFd<'_>, region: u32, ranges: &[Range<u64>]) -> io::Result<OwnedFd> {
            self.call(RawCall::VfioDeviceDmaBuf)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_device_dma_buf(device, region, ranges) }
        }
        fn procmap_query(&self, address: usize) -> io::Result<Option<Vma>> {
            self.call(RawCall::ProcmapQuery)?;
            Linux.procmap_query(address)
        }
        unsafe fn iommufd_ioas_alloc(&self, iommufd: BorrowedFd<'_>) -> io::Result<u32> {
            self.call(RawCall::IommufdIoasAlloc)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.iommufd_ioas_alloc(iommufd) }
        }
        unsafe fn vfio_bind_iommufd(&self, device: BorrowedFd<'_>, iommufd: BorrowedFd<'_>) -> io::Result<u32> {
            self.call(RawCall::VfioBindIommufd)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_bind_iommufd(device, iommufd) }
        }
        unsafe fn vfio_attach_iommufd(&self, device: BorrowedFd<'_>, pt_id: u32) -> io::Result<u32> {
            self.call(RawCall::VfioAttachIommufd)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_attach_iommufd(device, pt_id) }
        }
        unsafe fn vfio_device_info(&self, device: BorrowedFd<'_>) -> io::Result<VfioDeviceInfo> {
            self.call(RawCall::VfioDeviceInfo)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_device_info(device) }
        }
        unsafe fn vfio_region_info(&self, device: BorrowedFd<'_>, region: u32) -> io::Result<DeviceRegion> {
            self.call(RawCall::VfioRegionInfo)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_region_info(device, region) }
        }
        unsafe fn vfio_irq_info(&self, device: BorrowedFd<'_>, index: u32) -> io::Result<VfioIrqInfo> {
            self.call(RawCall::VfioIrqInfo)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_irq_info(device, index) }
        }
        unsafe fn vfio_set_irqs(&self, device: BorrowedFd<'_>, index: u32, start: u32, eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<()> {
            self.call(RawCall::VfioSetIrqs)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_set_irqs(device, index, start, eventfds) }
        }
        unsafe fn vfio_unmask_irqs(&self, device: BorrowedFd<'_>, index: u32, start: u32, count: u32) -> io::Result<()> {
            self.call(RawCall::VfioUnmaskIrqs)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_unmask_irqs(device, index, start, count) }
        }
        unsafe fn vfio_device_reset(&self, device: BorrowedFd<'_>) -> io::Result<()> {
            self.call(RawCall::VfioDeviceReset)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.vfio_device_reset(device) }
        }
        unsafe fn dfl_port_info(&self, port: BorrowedFd<'_>) -> io::Result<DflPortInfo> {
            self.call(RawCall::DflPortInfo)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dfl_port_info(port) }
        }
        unsafe fn dfl_port_region_info(&self, port: BorrowedFd<'_>, region: u32) -> io::Result<DeviceRegion> {
            self.call(RawCall::DflPortRegionInfo)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dfl_port_region_info(port, region) }
        }
        unsafe fn dfl_port_reset(&self, port: BorrowedFd<'_>) -> io::Result<()> {
            self.call(RawCall::DflPortReset)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dfl_port_reset(port) }
        }
        unsafe fn dfl_port_set_irqs(&self, port: BorrowedFd<'_>, irq: DflIrq, start: u32, eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<()> {
            self.call(RawCall::DflPortSetIrqs)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dfl_port_set_irqs(port, irq, start, eventfds) }
        }
        unsafe fn dfl_fme_port_pr(&self, fme: BorrowedFd<'_>, port_id: u32, image: &[u8]) -> io::Result<()> {
            self.call(RawCall::DflFmePortPr)?;
            // SAFETY: the caller's contract, passed on to `Linux`.
            unsafe { Linux.dfl_fme_port_pr(fme, port_id, image) }
        }
    };
}

pub(super) use vfio_overrides;
