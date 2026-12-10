//! `Kernel`'s rows for devices, Unix-domain sockets, shared memory and file facts.

/// Expands to `Kernel`'s rows for devices, Unix-domain sockets, shared memory and file facts.
macro_rules! device_rows {
    () => {
        /// `ioctl(SIOCETHTOOL, ETHTOOL_GDRVINFO)` on network interface `ifname`, through a socket
        /// of its own (`socket(2)` then `ioctl(2)`).
        #[inline]
        #[track_caller]
        fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<DrvInfo> {
            admit!(self, EthtoolDrvinfo);
            raw::ethtool_drvinfo(ifname)
        }

        /// `ioctl(IOMMU_OPTION)`.
        ///
        /// # Safety
        ///
        /// `iommufd` is a `/dev/iommu` descriptor: another device would read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn iommufd_option(&self, iommufd: BorrowedFd<'_>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
            admit!(self, IommufdOption);
            // SAFETY: the caller's contract, which is `raw::iommufd_option`'s.
            unsafe { raw::iommufd_option(iommufd, option, object_id, set) }
        }
        /// `ioctl(IOMMU_IOAS_IOVA_RANGES)`.
        ///
        /// # Safety
        ///
        /// As [`iommufd_option`](Self::iommufd_option).
        #[inline]
        #[track_caller]
        unsafe fn iommufd_iova_ranges(&self, iommufd: BorrowedFd<'_>, ioas_id: u32) -> io::Result<IovaRanges> {
            admit!(self, IommufdIovaRanges);
            // SAFETY: the caller's contract, which is `raw::iommufd_iova_ranges`'s.
            unsafe { raw::iommufd_iova_ranges(iommufd, ioas_id) }
        }
        /// `ioctl(IOMMU_IOAS_MAP)` of `[user_va, user_va + length)` at `iova`.
        ///
        /// # Safety
        ///
        /// As [`iommufd_option`](Self::iommufd_option), and the device's access to the range is the
        /// caller's to keep apart from Rust references.
        #[inline]
        #[track_caller]
        unsafe fn iommufd_map(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, user_va: usize, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
            admit!(self, IommufdMap);
            // SAFETY: the caller's contract, which is `raw::iommufd_map`'s.
            unsafe { raw::iommufd_map(iommufd, ioas_id, user_va, length, iova, flags) }
        }
        /// `ioctl(IOMMU_IOAS_UNMAP)`.
        ///
        /// # Safety
        ///
        /// As [`iommufd_option`](Self::iommufd_option).
        #[inline]
        #[track_caller]
        unsafe fn iommufd_unmap(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
            admit!(self, IommufdUnmap);
            // SAFETY: the caller's contract, which is `raw::iommufd_unmap`'s.
            unsafe { raw::iommufd_unmap(iommufd, ioas_id, iova, length) }
        }
        /// `ioctl(DFL_FPGA_PORT_DMA_MAP)` of `[user_addr, user_addr + length)`.
        ///
        /// # Safety
        ///
        /// `port` is a DFL port descriptor, and the accelerator's access to the range is the caller's
        /// to keep apart from Rust references.
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_dma_map(&self, port: BorrowedFd<'_>, user_addr: usize, length: u64) -> io::Result<u64> {
            admit!(self, DflPortDmaMap);
            // SAFETY: the caller's contract, which is `raw::dfl_port_dma_map`'s.
            unsafe { raw::dfl_port_dma_map(port, user_addr, length) }
        }
        /// `ioctl(DFL_FPGA_PORT_DMA_UNMAP)`.
        ///
        /// # Safety
        ///
        /// `port` is a DFL port descriptor.
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_dma_unmap(&self, port: BorrowedFd<'_>, iova: u64) -> io::Result<()> {
            admit!(self, DflPortDmaUnmap);
            // SAFETY: the caller's contract, which is `raw::dfl_port_dma_unmap`'s.
            unsafe { raw::dfl_port_dma_unmap(port, iova) }
        }

        /// `socketpair(AF_UNIX, SOCK_STREAM)`, close-on-exec.
        #[inline]
        #[track_caller]
        fn unix_pair(&self) -> io::Result<(OwnedFd, OwnedFd)> {
            admit!(self, UnixPair);
            raw::unix_pair()
        }
        /// `socket(2)` and `bind(2)` then `listen(2)` of a Unix stream socket at `path`.
        #[inline]
        #[track_caller]
        fn unix_bind(&self, path: &Path) -> io::Result<OwnedFd> {
            admit!(self, UnixBind);
            raw::unix_bind(path.as_os_str().as_encoded_bytes())
        }
        /// `socket(2)` and `connect(2)` of a Unix stream socket to `path`.
        #[inline]
        #[track_caller]
        fn unix_connect(&self, path: &Path) -> io::Result<OwnedFd> {
            admit!(self, UnixConnect);
            raw::unix_connect(path.as_os_str().as_encoded_bytes())
        }
        /// `accept4(2)`, close-on-exec.
        #[inline]
        #[track_caller]
        fn unix_accept(&self, listener: BorrowedFd<'_>) -> io::Result<OwnedFd> {
            admit!(self, UnixAccept);
            raw::unix_accept(listener)
        }
        /// `sendmsg(2)` of `bytes` with `fds` as `SCM_RIGHTS`: the bytes sent.
        #[inline]
        #[track_caller]
        fn send_fds(&self, socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
            admit!(self, SendFds);
            raw::send_fds(socket, fds, bytes)
        }
        /// `recvmsg(2)` into `buf`, taking up to `max_fds` descriptors: the bytes read and the
        /// descriptors.
        #[inline]
        #[track_caller]
        fn recv_fds(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
            admit!(self, RecvFds);
            raw::recv_fds(socket, buf, max_fds)
        }

        /// `shm_open(3)` of `name`, read and write, close-on-exec: a new region, exclusively, mode
        /// `0600`, when `create`; else the region of that name. glibc makes it an `openat` under
        /// `/dev/shm`.
        #[inline]
        #[track_caller]
        fn shm_open(&self, name: &CStr, create: bool) -> io::Result<OwnedFd> {
            admit!(self, ShmOpen);
            raw_shm::shm_open(name, create)
        }
        /// `shm_unlink(3)`.
        #[inline]
        #[track_caller]
        fn shm_unlink(&self, name: &CStr) -> io::Result<()> {
            admit!(self, ShmUnlink);
            raw_shm::shm_unlink(name)
        }
        /// `fstat(2)`.
        #[inline]
        #[track_caller]
        fn fstat(&self, fd: BorrowedFd<'_>) -> io::Result<Metadata> {
            admit!(self, Fstat);
            raw_fs::fstat(fd)
        }
        /// `fstatfs(2)`.
        #[inline]
        #[track_caller]
        fn fstatfs(&self, fd: BorrowedFd<'_>) -> io::Result<StatFs> {
            admit!(self, Fstatfs);
            raw_fs::fstatfs(fd)
        }
    };
}

pub(super) use device_rows;
