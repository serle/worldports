//! `Kernel`'s rows for a device handed to user space: VFIO's and DFL's typed requests.

/// Expands to `Kernel`'s rows for VFIO devices and DFL FPGAs.
macro_rules! vfio_rows {
    () => {
        /// `ioctl(IOMMU_IOAS_ALLOC)`.
        ///
        /// # Safety
        ///
        /// `iommufd` is a `/dev/iommu` descriptor.
        #[inline]
        #[track_caller]
        unsafe fn iommufd_ioas_alloc(&self, iommufd: BorrowedFd<'_>) -> io::Result<u32> {
            admit!(self, IommufdIoasAlloc);
            // SAFETY: the caller's contract, which is `raw::iommufd_ioas_alloc`'s.
            unsafe { raw::iommufd_ioas_alloc(iommufd) }
        }
        /// `ioctl(VFIO_DEVICE_BIND_IOMMUFD)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor and `iommufd` a `/dev/iommu` one.
        #[inline]
        #[track_caller]
        unsafe fn vfio_bind_iommufd(&self, device: BorrowedFd<'_>, iommufd: BorrowedFd<'_>) -> io::Result<u32> {
            admit!(self, VfioBindIommufd);
            // SAFETY: the caller's contract, which is `raw::vfio_bind_iommufd`'s.
            unsafe { raw::vfio_bind_iommufd(device, iommufd) }
        }
        /// `ioctl(VFIO_DEVICE_ATTACH_IOMMUFD_PT)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_attach_iommufd(&self, device: BorrowedFd<'_>, pt_id: u32) -> io::Result<u32> {
            admit!(self, VfioAttachIommufd);
            // SAFETY: the caller's contract, which is `raw::vfio_attach_iommufd`'s.
            unsafe { raw::vfio_attach_iommufd(device, pt_id) }
        }
        /// `ioctl(VFIO_DEVICE_GET_INFO)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_device_info(&self, device: BorrowedFd<'_>) -> io::Result<VfioDeviceInfo> {
            admit!(self, VfioDeviceInfo);
            // SAFETY: the caller's contract, which is `raw::vfio_device_info`'s.
            unsafe { raw::vfio_device_info(device) }
        }
        /// `ioctl(VFIO_DEVICE_GET_REGION_INFO)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_region_info(&self, device: BorrowedFd<'_>, region: u32) -> io::Result<DeviceRegion> {
            admit!(self, VfioRegionInfo);
            // SAFETY: the caller's contract, which is `raw::vfio_region_info`'s.
            unsafe { raw::vfio_region_info(device, region) }
        }
        /// `ioctl(VFIO_DEVICE_GET_IRQ_INFO)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_irq_info(&self, device: BorrowedFd<'_>, index: u32) -> io::Result<VfioIrqInfo> {
            admit!(self, VfioIrqInfo);
            // SAFETY: the caller's contract, which is `raw::vfio_irq_info`'s.
            unsafe { raw::vfio_irq_info(device, index) }
        }
        /// `ioctl(VFIO_DEVICE_SET_IRQS)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_set_irqs(&self, device: BorrowedFd<'_>, index: u32, start: u32, eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<()> {
            admit!(self, VfioSetIrqs);
            // SAFETY: the caller's contract, which is `raw::vfio_set_irqs`'s.
            unsafe { raw::vfio_set_irqs(device, index, start, eventfds) }
        }
        /// `ioctl(VFIO_DEVICE_SET_IRQS)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_unmask_irqs(&self, device: BorrowedFd<'_>, index: u32, start: u32, count: u32) -> io::Result<()> {
            admit!(self, VfioUnmaskIrqs);
            // SAFETY: the caller's contract, which is `raw::vfio_unmask_irqs`'s.
            unsafe { raw::vfio_unmask_irqs(device, index, start, count) }
        }
        /// `ioctl(VFIO_DEVICE_RESET)`.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_device_reset(&self, device: BorrowedFd<'_>) -> io::Result<()> {
            admit!(self, VfioDeviceReset);
            // SAFETY: the caller's contract, which is `raw::vfio_device_reset`'s.
            unsafe { raw::vfio_device_reset(device) }
        }
        /// `ioctl(DFL_FPGA_PORT_GET_INFO)`.
        ///
        /// # Safety
        ///
        /// `port` is a DFL port descriptor.
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_info(&self, port: BorrowedFd<'_>) -> io::Result<DflPortInfo> {
            admit!(self, DflPortInfo);
            // SAFETY: the caller's contract, which is `raw::dfl_port_info`'s.
            unsafe { raw::dfl_port_info(port) }
        }
        /// `ioctl(DFL_FPGA_PORT_GET_REGION_INFO)`.
        ///
        /// # Safety
        ///
        /// `port` is a DFL port descriptor.
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_region_info(&self, port: BorrowedFd<'_>, region: u32) -> io::Result<DeviceRegion> {
            admit!(self, DflPortRegionInfo);
            // SAFETY: the caller's contract, which is `raw::dfl_port_region_info`'s.
            unsafe { raw::dfl_port_region_info(port, region) }
        }
        /// `ioctl(DFL_FPGA_PORT_RESET)`.
        ///
        /// # Safety
        ///
        /// `port` is a DFL port descriptor.
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_reset(&self, port: BorrowedFd<'_>) -> io::Result<()> {
            admit!(self, DflPortReset);
            // SAFETY: the caller's contract, which is `raw::dfl_port_reset`'s.
            unsafe { raw::dfl_port_reset(port) }
        }
        /// `ioctl(DFL_FPGA_PORT_UINT_SET_IRQ` or `DFL_FPGA_PORT_ERR_SET_IRQ)`.
        ///
        /// # Safety
        ///
        /// `port` is a DFL port descriptor.
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_set_irqs(&self, port: BorrowedFd<'_>, irq: DflIrq, start: u32, eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<()> {
            admit!(self, DflPortSetIrqs);
            // SAFETY: the caller's contract, which is `raw::dfl_port_set_irqs`'s.
            unsafe { raw::dfl_port_set_irqs(port, irq, start, eventfds) }
        }
        /// `ioctl(DFL_FPGA_FME_PORT_PR)`.
        ///
        /// # Safety
        ///
        /// `fme` is a DFL management engine descriptor.
        #[inline]
        #[track_caller]
        unsafe fn dfl_fme_port_pr(&self, fme: BorrowedFd<'_>, port_id: u32, image: &[u8]) -> io::Result<()> {
            admit!(self, DflFmePortPr);
            // SAFETY: the caller's contract, which is `raw::dfl_fme_port_pr`'s.
            unsafe { raw::dfl_fme_port_pr(fme, port_id, image) }
        }
    };
}

pub(super) use vfio_rows;
