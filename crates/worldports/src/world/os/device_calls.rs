//! `Os`'s calls on devices and randomness.

/// Expands to `Os`'s calls on devices and randomness.
macro_rules! device_calls {
    () => {
        fallible! {
            // ------------------------------------------------------------------ devices and randomness

            /// Reads IOMMUFD option `option` of object `object_id` (`set` `None`, `IOMMU_OPTION_OP_GET`),
            /// or sets it (`IOMMU_OPTION_OP_SET`), and returns its value after (`ioctl` `IOMMU_OPTION`).
            ///
            /// # Safety
            ///
            /// `iommufd` is a descriptor of `/dev/iommu`: a descriptor of another driver may read the
            /// request number as its own request and write past the argument.
            ///
            /// # Errors
            /// As `IOMMU_OPTION`: `EOPNOTSUPP` for an option the kernel lacks.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn iommufd_option(&self, iommufd: &impl AsDescriptor<Self>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64>;
            /// Returns the IOVA ranges IOAS `ioas_id` can map and the alignment a map needs (`ioctl`
            /// `IOMMU_IOAS_IOVA_RANGES`, asked again with room for as many ranges as the kernel's
            /// `EMSGSIZE` reports).
            ///
            /// # Safety
            ///
            /// As [`Os::iommufd_option`]: `iommufd` is a descriptor of `/dev/iommu`.
            ///
            /// # Errors
            /// As `IOMMU_IOAS_IOVA_RANGES`: `ENOENT` for no such IOAS.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn iommufd_iova_ranges(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32) -> io::Result<IovaRanges>;
            /// Maps `range` of the run into IOAS `ioas_id` for a device (`ioctl` `IOMMU_IOAS_MAP`), at
            /// `iova` with [`IoasMapFlags::FIXED_IOVA`], and returns the IOVA it landed at. The kernel pins
            /// the pages, charged against `RLIMIT_MEMLOCK` as the context's `RlimitMode` says.
            ///
            /// # Safety
            ///
            /// `iommufd` is a descriptor of `/dev/iommu`, as [`Os::iommufd_option`]. While the range stays
            /// mapped [`WRITEABLE`](IoasMapFlags::WRITEABLE), the device may write it at any moment, so no
            /// Rust reference points into it until [`Os::iommufd_unmap`] returns.
            ///
            /// # Errors
            /// As `IOMMU_IOAS_MAP`: `ENOMEM` past `RLIMIT_MEMLOCK`, `EEXIST` for a fixed IOVA in use.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn iommufd_map(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, map: &Self::Mapping, range: Range<usize>, iova: u64, flags: IoasMapFlags) -> io::Result<u64>;
            /// Unmaps `length` bytes at `iova` from IOAS `ioas_id` (`ioctl` `IOMMU_IOAS_UNMAP`), and returns
            /// the bytes unmapped.
            ///
            /// # Safety
            ///
            /// As [`Os::iommufd_option`]: `iommufd` is a descriptor of `/dev/iommu`.
            ///
            /// # Errors
            /// As `IOMMU_IOAS_UNMAP`: `ENOENT` when nothing is mapped there.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn iommufd_unmap(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64>;
            /// Maps `range` of the run for an FPGA port's accelerator (`ioctl` `DFL_FPGA_PORT_DMA_MAP`),
            /// and returns the IOVA the port gave it. The kernel pins the pages, charged against
            /// `RLIMIT_MEMLOCK`.
            ///
            /// # Safety
            ///
            /// `port` is a descriptor of a DFL FPGA port (`/dev/dfl-port.N`): a descriptor of another
            /// driver may read the request number as its own. While the range stays mapped the
            /// accelerator may write it at any moment, so no Rust reference points into it until
            /// [`Os::dfl_port_dma_unmap`] returns.
            ///
            /// # Errors
            /// As `DFL_FPGA_PORT_DMA_MAP`: `ENOMEM` past `RLIMIT_MEMLOCK`, `EINVAL` for a range that is
            /// not page-aligned.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_port_dma_map(&self, port: &impl AsDescriptor<Self>, map: &Self::Mapping, range: Range<usize>) -> io::Result<u64>;
            /// Unmaps the port's map at `iova` (`ioctl` `DFL_FPGA_PORT_DMA_UNMAP`).
            ///
            /// # Safety
            ///
            /// As [`Os::dfl_port_dma_map`]: `port` is a descriptor of a DFL FPGA port.
            ///
            /// # Errors
            /// As `DFL_FPGA_PORT_DMA_UNMAP`: `EINVAL` when nothing is mapped at `iova`.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn dfl_port_dma_unmap(&self, port: &impl AsDescriptor<Self>, iova: u64) -> io::Result<()>;
            /// Maps `range` of the run at `iova` for the devices of a VFIO type 1 container
            /// (`ioctl` `VFIO_IOMMU_MAP_DMA`). The kernel pins the pages, charged against
            /// `RLIMIT_MEMLOCK`.
            ///
            /// # Safety
            ///
            /// `container` is a descriptor of `/dev/vfio/vfio`: a descriptor of another driver may
            /// read the request number as its own. While the range stays mapped
            /// [`WRITE`](VfioDmaFlags::WRITE) a device may write it at any moment, so no Rust
            /// reference points into it until [`Os::vfio_unmap_dma`] returns.
            ///
            /// # Errors
            /// `EINVAL` for `flags` beyond `READ` and `WRITE` (built with `from_bits_retain`),
            /// before any call; as `VFIO_IOMMU_MAP_DMA`: `EINVAL` for a container with no IOMMU
            /// set or a range off a page boundary, `ENOMEM` past `RLIMIT_MEMLOCK`, `EEXIST` for an
            /// IOVA in use.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_map_dma(&self, container: &impl AsDescriptor<Self>, map: &Self::Mapping, range: Range<usize>, iova: u64, flags: VfioDmaFlags) -> io::Result<()>;
            /// Unmaps `size` bytes at `iova` from a VFIO type 1 container (`ioctl`
            /// `VFIO_IOMMU_UNMAP_DMA`), and returns the bytes unmapped.
            ///
            /// # Safety
            ///
            /// As [`Os::vfio_map_dma`]: `container` is a descriptor of `/dev/vfio/vfio`.
            ///
            /// # Errors
            /// As `VFIO_IOMMU_UNMAP_DMA`: `EINVAL` for a container with no IOMMU set.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_unmap_dma(&self, container: &impl AsDescriptor<Self>, iova: u64, size: u64) -> io::Result<u64>;
            /// Maps `range` of `file` (a memfd, or a VFIO device's dma-buf) into IOAS `ioas_id`
            /// (`ioctl` `IOMMU_IOAS_MAP_FILE`), at `iova` with [`IoasMapFlags::FIXED_IOVA`], and
            /// returns the IOVA it landed at. The map holds the file's pages, not a process's
            /// mapping of them.
            ///
            /// # Safety
            ///
            /// `iommufd` is a descriptor of `/dev/iommu`, as [`Os::iommufd_option`]. While the
            /// range stays mapped [`WRITEABLE`](IoasMapFlags::WRITEABLE), the device may write
            /// the file's pages at any moment, so no Rust reference points into a mapping of
            /// them until [`Os::iommufd_unmap`] returns.
            ///
            /// # Errors
            /// As `IOMMU_IOAS_MAP_FILE`: `EINVAL` for a file it cannot map, `ENOMEM` past
            /// `RLIMIT_MEMLOCK`, `EEXIST` for a fixed IOVA in use.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn iommufd_map_file(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, file: &impl AsDescriptor<Self>, range: Range<u64>, iova: u64, flags: IoasMapFlags) -> io::Result<u64>;
            /// Exports `ranges` of region `region` of a VFIO device (a PCI BAR) as one dma-buf
            /// (`ioctl` `VFIO_DEVICE_FEATURE` with `VFIO_DEVICE_FEATURE_DMA_BUF`), close-on-exec,
            /// for another device to reach peer to peer.
            ///
            /// # Safety
            ///
            /// `device` is a VFIO device descriptor (from `VFIO_GROUP_GET_DEVICE_FD` or a
            /// `/dev/vfio/devices/vfioN` node): a descriptor of another driver may read the
            /// request number as its own.
            ///
            /// # Errors
            /// `InvalidInput` for no ranges, asked of no kernel; as `VFIO_DEVICE_FEATURE`:
            /// `ENOTTY` from a device or kernel without the export, `EINVAL` for a range past the
            /// region.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn vfio_device_dma_buf(&self, device: &impl AsDescriptor<Self>, region: u32, ranges: &[Range<u64>]) -> io::Result<DmaBuf<Self::Fd>>;
        }
    };
}

pub(super) use device_calls;
