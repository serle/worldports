//! `Os`'s calls on a device handed to user space: a VFIO device's and a DFL FPGA's typed requests.

/// Expands to `Os`'s calls on VFIO devices and DFL FPGAs.
macro_rules! vfio_calls {
    () => {
        fallible! {
            // ------------------------------------------------------------------ devices in user space

            /// Makes an empty IOAS (an address space a device can be attached to) and returns its
            /// id (`ioctl` `IOMMU_IOAS_ALLOC`). It lives until the context closes.
            ///
            /// # Safety
            ///
            /// `iommufd` is a descriptor of `/dev/iommu`, as [`Os::iommufd_option`].
            ///
            /// # Errors
            /// As `IOMMU_IOAS_ALLOC`: `ENOMEM`.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn iommufd_ioas_alloc(&self, iommufd: &impl AsDescriptor<Self>) -> io::Result<u32>;
            /// Binds a VFIO device opened by its own node (`/dev/vfio/devices/vfioN`) to an IOMMUFD
            /// context, and returns its device id there (`ioctl` `VFIO_DEVICE_BIND_IOMMUFD`). Every
            /// other request on the device waits for it. Closing the device undoes it.
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`], and `iommufd`
            /// one of `/dev/iommu`.
            ///
            /// # Errors
            /// As `VFIO_DEVICE_BIND_IOMMUFD`: `EINVAL` for a device bound already or opened through
            /// its group.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_bind_iommufd(&self, device: &impl AsDescriptor<Self>, iommufd: &impl AsDescriptor<Self>) -> io::Result<u32>;
            /// Attaches a bound VFIO device to `pt_id`, an IOAS or a page table of its context, so
            /// its DMA goes through that map (`ioctl` `VFIO_DEVICE_ATTACH_IOMMUFD_PT`). Returns the
            /// id attached: the IOAS, or the page table the kernel chose. A second attach moves the
            /// device.
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`]. Once attached
            /// the device may reach every range mapped there: the promise of each map
            /// ([`Os::iommufd_map`]) covers this device too.
            ///
            /// # Errors
            /// As `VFIO_DEVICE_ATTACH_IOMMUFD_PT`: `ENOENT` for no such id, `EBUSY` while the
            /// device resets.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_attach_iommufd(&self, device: &impl AsDescriptor<Self>, pt_id: u32) -> io::Result<u32>;
            /// Returns a VFIO device's shape (`ioctl` `VFIO_DEVICE_GET_INFO`).
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`].
            ///
            /// # Errors
            /// As `VFIO_DEVICE_GET_INFO`: `EINVAL` before the device is bound.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_device_info(&self, device: &impl AsDescriptor<Self>) -> io::Result<VfioDeviceInfo>;
            /// Returns region `region` of a VFIO device, with the parts of it that can be mapped
            /// (`ioctl` `VFIO_DEVICE_GET_REGION_INFO`, asked again with room for what the kernel
            /// adds).
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`].
            ///
            /// # Errors
            /// As `VFIO_DEVICE_GET_REGION_INFO`: `EINVAL` for an index past the device's regions.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_region_info(&self, device: &impl AsDescriptor<Self>, region: u32) -> io::Result<DeviceRegion>;
            /// Returns interrupt index `index` of a VFIO device (`ioctl`
            /// `VFIO_DEVICE_GET_IRQ_INFO`).
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`].
            ///
            /// # Errors
            /// As `VFIO_DEVICE_GET_IRQ_INFO`: `EINVAL` for an index the device does not have.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_irq_info(&self, device: &impl AsDescriptor<Self>, index: u32) -> io::Result<VfioIrqInfo>;
            /// Has interrupts `start..` of index `index` each add one to its eventfd, `None` for an
            /// interrupt to stop (`ioctl` `VFIO_DEVICE_SET_IRQS` with `ACTION_TRIGGER`). No
            /// eventfds at all disables the whole index. The kernel holds its own reference to each
            /// eventfd.
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`].
            ///
            /// # Errors
            /// As `VFIO_DEVICE_SET_IRQS`: `EINVAL` for interrupts past the index's count.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_set_irqs(&self, device: &impl AsDescriptor<Self>, index: u32, start: u32, eventfds: &[Option<&Self::Fd>]) -> io::Result<()>;
            /// Unmasks `count` interrupts of index `index` from `start` (`ioctl`
            /// `VFIO_DEVICE_SET_IRQS` with `ACTION_UNMASK`). An
            /// [`AUTOMASKED`](crate::VfioIrqFlags::AUTOMASKED) one needs it after each signal.
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`].
            ///
            /// # Errors
            /// As `VFIO_DEVICE_SET_IRQS`: `ENOTTY` or `EINVAL` for an index that cannot be masked.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_unmask_irqs(&self, device: &impl AsDescriptor<Self>, index: u32, start: u32, count: u32) -> io::Result<()>;
            /// Resets a VFIO device (`ioctl` `VFIO_DEVICE_RESET`).
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor, as [`Os::vfio_device_dma_buf`].
            ///
            /// # Errors
            /// As `VFIO_DEVICE_RESET`: `ENOTTY` or `EINVAL` for a device without
            /// [`RESET`](crate::VfioDeviceFlags::RESET).
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_device_reset(&self, device: &impl AsDescriptor<Self>) -> io::Result<()>;
            /// Returns an FPGA port's shape (`ioctl` `DFL_FPGA_PORT_GET_INFO`).
            ///
            /// # Safety
            ///
            /// `port` is a descriptor of a DFL FPGA port, as [`Os::dfl_port_dma_map`].
            ///
            /// # Errors
            /// As `DFL_FPGA_PORT_GET_INFO`: `ENODEV` for a port that is gone.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_port_info(&self, port: &impl AsDescriptor<Self>) -> io::Result<DflPortInfo>;
            /// Returns region `region` of an FPGA port: 0 the accelerator's registers, 1 the signal
            /// tap (`ioctl` `DFL_FPGA_PORT_GET_REGION_INFO`).
            ///
            /// # Safety
            ///
            /// `port` is a descriptor of a DFL FPGA port, as [`Os::dfl_port_dma_map`].
            ///
            /// # Errors
            /// As `DFL_FPGA_PORT_GET_REGION_INFO`: `EINVAL` for a region the port does not have.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_port_region_info(&self, port: &impl AsDescriptor<Self>, region: u32) -> io::Result<DeviceRegion>;
            /// Resets an FPGA port and its accelerator (`ioctl` `DFL_FPGA_PORT_RESET`). A transfer
            /// running then fails, and can be made again.
            ///
            /// # Safety
            ///
            /// `port` is a descriptor of a DFL FPGA port, as [`Os::dfl_port_dma_map`].
            ///
            /// # Errors
            /// As `DFL_FPGA_PORT_RESET`: `ETIMEDOUT` for a port that does not answer.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_port_reset(&self, port: &impl AsDescriptor<Self>) -> io::Result<()>;
            /// Has an FPGA port's interrupts `start..` each add one to its eventfd, `None` for an
            /// interrupt to stop (`ioctl` `DFL_FPGA_PORT_UINT_SET_IRQ`, or
            /// `DFL_FPGA_PORT_ERR_SET_IRQ`). The kernel holds its own reference to each eventfd.
            ///
            /// # Safety
            ///
            /// `port` is a descriptor of a DFL FPGA port, as [`Os::dfl_port_dma_map`].
            ///
            /// # Errors
            /// As the request: `EINVAL` for no eventfds, or for interrupts past those the port has.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_port_set_irqs(&self, port: &impl AsDescriptor<Self>, irq: DflIrq, start: u32, eventfds: &[Option<&Self::Fd>]) -> io::Result<()>;
            /// Loads a partial bitstream into port `port_id` through the FPGA's management engine
            /// (`ioctl` `DFL_FPGA_FME_PORT_PR`), and returns once the hardware has taken it.
            ///
            /// # Safety
            ///
            /// `fme` is a descriptor of a DFL management engine (`/dev/dfl-fme.N`): a descriptor of
            /// another driver may read the request number as its own.
            ///
            /// # Errors
            /// As `DFL_FPGA_FME_PORT_PR`: `EINVAL` for no such port or an image that is not for it,
            /// `EIO` for an error the hardware found while loading; `InvalidInput` for an image
            /// past 4 GiB.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_fme_port_pr(&self, fme: &impl AsDescriptor<Self>, port_id: u32, image: &[u8]) -> io::Result<()>;
        }
    };
}

pub(super) use vfio_calls;
