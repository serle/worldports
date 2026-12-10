//! `Os`'s calls on Unix-domain sockets, devices and randomness.

/// Expands to `Os`'s calls on Unix-domain sockets, devices and randomness.
macro_rules! device_calls {
    () => {
        fallible! {
            // ------------------------------------------------------------------ Unix-domain sockets

            /// Creates a connected pair of Unix sockets (`socketpair(2)` `AF_UNIX`, `SOCK_SEQPACKET`,
            /// close-on-exec).
            ///
            /// # Errors
            /// As `socketpair(2)`.
            fn unix_pair(&self) -> io::Result<(Self::UnixSocket, Self::UnixSocket)>;
            /// Listens on a Unix socket at `path` (`socket(2)` `AF_UNIX` `SOCK_SEQPACKET`, `bind(2)`,
            /// `listen(2)`).
            ///
            /// # Errors
            /// As `bind(2)` and `listen(2)`.
            fn unix_bind(&self, path: &Path) -> io::Result<Self::UnixSocket>;
            /// Connects to the Unix socket at `path` (`socket(2)` `AF_UNIX` `SOCK_SEQPACKET`,
            /// `connect(2)`).
            ///
            /// # Errors
            /// As `connect(2)`.
            fn unix_connect(&self, path: &Path) -> io::Result<Self::UnixSocket>;
            /// Accepts a connection on a listening socket, close-on-exec (`accept4(2)`).
            ///
            /// # Errors
            /// As `accept(2)`.
            fn unix_accept(&self, listener: &Self::UnixSocket) -> io::Result<Self::UnixSocket>;
            /// Sends `bytes` with `fds` as `SCM_RIGHTS` (`sendmsg(2)`), and returns the bytes sent.
            ///
            /// # Errors
            /// As `sendmsg(2)`.
            fn send_fds(&self, socket: &Self::UnixSocket, fds: &[&dyn AsDescriptor<Self>], bytes: &[u8]) -> io::Result<usize>;
            /// Receives one message into `buf` with at most `max_fds` descriptors (`recvmsg(2)`,
            /// `SCM_RIGHTS`, close-on-exec), and returns the bytes received and the descriptors.
            ///
            /// # Errors
            /// As `recvmsg(2)`; and [`FdsTruncated`] (inside the `io::Error`, kind `Other`) when the
            /// message carried more descriptors than `max_fds`, holding those that arrived. The cut
            /// holds this part's own descriptors, `FdsTruncated<Self::Fd>`: a part forwarding to
            /// another part's `recv_fds` makes its cut its own with [`FdsTruncated::rewrap`].
            fn recv_fds(&self, socket: &Self::UnixSocket, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<Self::Fd>)>;

            // ------------------------------------------------------------------ devices and randomness

            /// Returns the driver information of interface `ifname` (`ioctl` `SIOCETHTOOL` with
            /// `ETHTOOL_GDRVINFO`): the kernel's `struct ethtool_drvinfo`.
            ///
            /// # Errors
            /// As the `ioctl`: `ENODEV` for an interface that does not exist.
            fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<DrvInfo>;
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
            /// Fills `buf` with random bytes (`getrandom(2)`), and returns the bytes written.
            ///
            /// # Errors
            /// As `getrandom(2)`.
            fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize>;
        }
    };
}

pub(super) use device_calls;
