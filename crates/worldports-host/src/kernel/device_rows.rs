//! `Kernel`'s rows for devices, shared memory and file facts.

/// Expands to `Kernel`'s rows for devices, shared memory and file facts.
macro_rules! device_rows {
    () => {
        /// `epoll_create1(2)`, close-on-exec.
        #[inline]
        #[track_caller]
        fn epoll_create1(&self) -> io::Result<OwnedFd> {
            admit!(self, EpollCreate1);
            raw::epoll_create1()
        }
        /// `epoll_ctl(2)`: `op` of `fd` in poller `epfd`, with `events` and `data` for an add or a
        /// modify.
        #[inline]
        #[track_caller]
        fn epoll_ctl(&self, epfd: BorrowedFd<'_>, op: EpollCtl, fd: BorrowedFd<'_>, events: u32, data: u64) -> io::Result<()> {
            admit!(self, EpollCtl);
            raw::epoll_ctl(epfd, op, fd, events, data)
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
        /// `ioctl(UDMABUF_CREATE)` of `[offset, offset + size)` of `memfd`, close-on-exec.
        ///
        /// # Safety
        ///
        /// `dev` is a descriptor of `/dev/udmabuf`: another driver would read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn udmabuf_create(&self, dev: BorrowedFd<'_>, memfd: BorrowedFd<'_>, offset: u64, size: u64) -> io::Result<OwnedFd> {
            admit!(self, UdmabufCreate);
            // SAFETY: the caller's contract, which is `raw::udmabuf_create`'s.
            unsafe { raw::udmabuf_create(dev, memfd, offset, size) }
        }
        /// `ioctl(UDMABUF_CREATE_LIST)` of `items` (a memfd, an offset, a size), close-on-exec.
        ///
        /// # Safety
        ///
        /// As [`udmabuf_create`](Self::udmabuf_create): `dev` is a descriptor of `/dev/udmabuf`.
        #[inline]
        #[track_caller]
        unsafe fn udmabuf_create_list(&self, dev: BorrowedFd<'_>, items: &[(BorrowedFd<'_>, u64, u64)]) -> io::Result<OwnedFd> {
            admit!(self, UdmabufCreateList);
            // SAFETY: the caller's contract, which is `raw::udmabuf_create_list`'s.
            unsafe { raw::udmabuf_create_list(dev, items) }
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
        /// `ioctl(VFIO_IOMMU_MAP_DMA)` of `[vaddr, vaddr + size)` at `iova`.
        ///
        /// # Safety
        ///
        /// `container` is a VFIO container (`/dev/vfio/vfio`), and while the range stays mapped
        /// writable a device may write it, which the caller keeps apart from Rust references.
        #[inline]
        #[track_caller]
        unsafe fn vfio_map_dma(&self, container: BorrowedFd<'_>, vaddr: usize, size: u64, iova: u64, flags: VfioDmaFlags) -> io::Result<()> {
            admit!(self, VfioMapDma);
            // SAFETY: the caller's contract, which is `raw::vfio_map_dma`'s.
            unsafe { raw::vfio_map_dma(container, vaddr, size, iova, flags) }
        }
        /// `ioctl(VFIO_IOMMU_UNMAP_DMA)`: the bytes unmapped.
        ///
        /// # Safety
        ///
        /// `container` is a VFIO container.
        #[inline]
        #[track_caller]
        unsafe fn vfio_unmap_dma(&self, container: BorrowedFd<'_>, iova: u64, size: u64) -> io::Result<u64> {
            admit!(self, VfioUnmapDma);
            // SAFETY: the caller's contract, which is `raw::vfio_unmap_dma`'s.
            unsafe { raw::vfio_unmap_dma(container, iova, size) }
        }
        /// `ioctl(IOMMU_IOAS_MAP_FILE)` of `[start, start + length)` of `file`: the IOVA.
        ///
        /// # Safety
        ///
        /// As [`iommufd_map`](Self::iommufd_map): `iommufd` is a `/dev/iommu` descriptor, and the
        /// device's access to the file's pages is the caller's.
        #[inline]
        #[track_caller]
        #[expect(clippy::too_many_arguments, reason = "the request's fields, one argument each")]
        unsafe fn iommufd_map_file(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, file: BorrowedFd<'_>, start: u64, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
            admit!(self, IommufdMapFile);
            // SAFETY: the caller's contract, which is `raw::iommufd_map_file`'s.
            unsafe { raw::iommufd_map_file(iommufd, ioas_id, file, start, length, iova, flags) }
        }
        /// `ioctl(VFIO_DEVICE_FEATURE)` `GET` of `DMA_BUF`: `ranges` of region `region` as a
        /// dma-buf, close-on-exec.
        ///
        /// # Safety
        ///
        /// `device` is a VFIO device descriptor.
        #[inline]
        #[track_caller]
        unsafe fn vfio_device_dma_buf(&self, device: BorrowedFd<'_>, region: u32, ranges: &[Range<u64>]) -> io::Result<OwnedFd> {
            admit!(self, VfioDeviceDmaBuf);
            // SAFETY: the caller's contract, which is `raw::vfio_device_dma_buf`'s.
            unsafe { raw::vfio_device_dma_buf(device, region, ranges) }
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
