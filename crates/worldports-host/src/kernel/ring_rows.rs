//! `Kernel`'s rows for the completion ring: its setup and its registered tables.

/// Expands to `Kernel`'s rows for the completion ring.
macro_rules! ring_rows {
    () => {
        /// `io_uring_setup(2)` of `entries` with `params`, which the kernel completes with the
        /// ring's layout (*Ring geometry*).
        #[inline]
        #[track_caller]
        fn io_uring_setup(&self, entries: u32, params: &mut RingParams) -> io::Result<OwnedFd> {
            admit!(self, IoUringSetup);
            raw::io_uring_setup(entries, params)
        }
        /// `io_uring_register(2)` of `op`, which hands the kernel no memory: the fixed-file
        /// table, the registered-buffer table's size, a buffer ring given up.
        #[inline]
        #[track_caller]
        fn io_uring_register(&self, ring: BorrowedFd<'_>, op: RingRegister<'_>) -> io::Result<u32> {
            admit!(self, IoUringRegister);
            raw::io_uring_register(ring, op)
        }
        /// `io_uring_register(2)` of `op`, which hands the kernel memory it keeps writing or
        /// reading: registered buffers, a receive pool's buffer ring (*Ring memory*).
        ///
        /// # Safety
        ///
        /// The memory `op` names stays mapped, and is the kernel's alone to write while an
        /// operation the ring submitted may use it, until the ring's drop.
        #[inline]
        #[track_caller]
        unsafe fn io_uring_register_memory(&self, ring: BorrowedFd<'_>, op: RingMemory) -> io::Result<u32> {
            admit!(self, IoUringRegisterMemory);
            // SAFETY: this method's contract, passed on unchanged.
            unsafe { raw::io_uring_register_memory(ring, op) }
        }
        /// `io_uring_register(2)` of `IORING_REGISTER_ZCRX_IFQ`: an interface queue registered for
        /// zero-copy receives into `req`'s area, with its refill ring, and what the kernel
        /// answered of it (*Ring memory*).
        ///
        /// # Safety
        ///
        /// The area and the refill ring stay mapped until the ring is closed; the card may write
        /// any of the area the program has not been lent, and the kernel writes the refill ring's
        /// head, so no Rust reference points into either.
        #[inline]
        #[track_caller]
        unsafe fn io_uring_register_zcrx(&self, ring: BorrowedFd<'_>, req: ZcrxRequest) -> io::Result<ZcrxRegistered> {
            admit!(self, IoUringRegisterZcrx);
            // SAFETY: this method's contract, passed on unchanged.
            unsafe { raw::io_uring_register_zcrx(ring, req) }
        }
        /// `ioctl(NVME_IOCTL_ID)`: the namespace id of the namespace device `fd` (*NVMe facts*).
        #[inline]
        #[track_caller]
        fn nvme_ns_id(&self, fd: BorrowedFd<'_>) -> io::Result<u32> {
            admit!(self, NvmeNsId);
            raw::nvme_ns_id(fd)
        }
        /// `ioctl(NVME_IOCTL_ADMIN_CMD)` of an Identify of the page `cns` names, of namespace
        /// `nsid` (0 for the controller's pages) (*NVMe facts*).
        #[inline]
        #[track_caller]
        fn nvme_identify(&self, fd: BorrowedFd<'_>, nsid: u32, cns: Cns) -> io::Result<IdentifyPage> {
            admit!(self, NvmeIdentify);
            raw::nvme_identify(fd, nsid, cns)
        }
    };
}

pub(super) use ring_rows;
