//! `Net`'s `AF_XDP` calls: the UMEM, the bind, the kicks and the two reads.

/// Expands to `Net`'s `AF_XDP` calls. Each answers `Unsupported` on a part that does not serve
/// them.
macro_rules! xdp_calls {
    () => {
        /// Maps the memory of a UMEM (`cfg.chunks` chunks of `cfg.chunk_size` bytes) and registers
        /// it with the kernel, which pins its pages (`socket(AF_XDP)`, `XDP_UMEM_REG`). The pages
        /// are faulted in here, on the calling thread.
        ///
        /// # Errors
        /// `EPERM` without `CAP_NET_RAW`; `EINVAL` for no chunks, or headroom that leaves a chunk
        /// no room; `ENOMEM` when the memory cannot be mapped (an empty huge-page pool) or the
        /// process has used all 65,536 UMEM tags; `ENOBUFS` past the locked-memory limit.
        fn xdp_umem(&self, cfg: &XdpUmemConfig) -> io::Result<Self::XdpUmem> {
            let _ = cfg;
            Err(unsupported())
        }

        /// Registers a UMEM over memory the caller mapped: `cfg.chunks` chunks of `cfg.chunk_size`
        /// bytes starting `offset` bytes into `map`, whose pages the kernel pins. The UMEM takes
        /// `map` and keeps it until it is dropped. `cfg.pages` is not read: the pages are the
        /// mapping's, huge ones (`MapFlags::HUGETLB`, a hugetlbfs file) included.
        ///
        /// `map` is any [`Mapped`](crate::Mapped) value: the part's own mapping, which the UMEM
        /// then owns and unmaps at its drop, or a **share** of a block the caller keeps (a
        /// counted handle that implements `Mapped`), which the UMEM only holds, so the block
        /// stays the caller's and can be registered with other devices at the same time.
        ///
        /// While the UMEM lives, **no Rust reference** reaches the range except through its
        /// frames: that is what [`Mapped`](crate::Mapped) promises of the other shares. Another
        /// device may hold a registration of the same pages (an RDMA memory region, a GPU's
        /// host registration), made through another share; what it reads and writes there is
        /// the promise of that registration's own `unsafe` call, and the program keeps a
        /// device's writes out of a chunk for as long as it holds that chunk's frame. A second
        /// UMEM over the same pages is not refused by the kernel and is not for a share to
        /// allow: two UMEMs would each give a frame to the same bytes.
        ///
        /// The mapping must be readable and writable, and `offset` a multiple of the page size.
        /// Bytes of the mapping outside the range stay mapped and unused.
        ///
        /// # Errors
        /// Each hands `map` back. `EINVAL` for no chunks, an `offset` off a page boundary, a range
        /// that runs past the mapping, or headroom that leaves a chunk no room, all before any
        /// call; `EPERM` without `CAP_NET_RAW`; `EFAULT` for a mapping that cannot be written;
        /// `ENOMEM` once the process has used all 65,536 UMEM tags; `ENOBUFS` past the
        /// locked-memory limit.
        fn xdp_umem_over<M: Mapped + 'static>(&self, map: M, offset: usize, cfg: &XdpUmemConfig) -> Result<Self::XdpUmem, HandBackError<M>> {
            let _ = (offset, cfg);
            Err(HandBackError { error: unsupported(), value: map })
        }

        /// Registers a UMEM over memory this crate did not map (a device library's pool):
        /// `cfg.chunks` chunks of `cfg.chunk_size` bytes at `memory`, a page boundary. The UMEM
        /// keeps nothing mapped: that is the caller's to do. `cfg.pages` is not read. Prefer
        /// [`xdp_umem_over`](Self::xdp_umem_over) for memory an [`Os`](crate::Os) call mapped.
        ///
        /// # Safety
        /// Until the UMEM is dropped:
        /// - the whole range stays mapped, readable and writable, and no call unmaps it, changes
        ///   its protection or replaces its pages;
        /// - no Rust reference to a byte of it is made except through the UMEM's frames, or by
        ///   the holder of an [`XdpBuffer`](crate::XdpBuffer) part of it while no frame of that
        ///   part exists;
        /// - no other UMEM is registered over any of it (the kernel would accept one);
        /// - whatever else writes the pages (another device the memory is registered with) never
        ///   writes a chunk while the program holds that chunk's frame.
        ///
        /// # Errors
        /// As [`xdp_umem_over`](Self::xdp_umem_over).
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn xdp_umem_over_raw(&self, memory: NonNull<u8>, cfg: &XdpUmemConfig) -> io::Result<Self::XdpUmem> {
            let _ = (memory, cfg);
            Err(unsupported())
        }

        /// Binds an `AF_XDP` socket on `umem` to one queue of one interface, with its four rings
        /// mapped, and answers its two halves. The first bind on a UMEM binds the UMEM's own
        /// descriptor, and each later one a descriptor of its own that shares the UMEM
        /// (`XDP_SHARED_UMEM`), for another queue or another interface.
        /// A sharing socket runs in the first socket's mode, which the kernel fixes for the UMEM:
        /// a later `bind` that asks for another mode or another need-wakeup is `InvalidInput`.
        ///
        /// The socket receives nothing until a crate that loads XDP programs steers frames to it:
        /// it takes either half as the socket's descriptor. The socket closes when both halves are
        /// dropped; the first socket's queue is released only once the UMEM is dropped too, since
        /// the UMEM keeps that descriptor for the later binds.
        ///
        /// # Errors
        /// `EBUSY` while the queue has another socket, and for a few milliseconds after one left it
        /// (try again; a UMEM whose first bind failed binds again with the same ring sizes only,
        /// `InvalidInput` otherwise); `ENODEV` for no such interface; `EOPNOTSUPP` for zero-copy on
        /// a driver without it; `EINVAL` for a queue the interface lacks or a ring size that is no
        /// power of two; `EPERM`; `Forked` in a forked child.
        fn xdp_bind(&self, umem: &Self::XdpUmem, bind: &XdpBind) -> io::Result<(Self::XdpRx, Self::XdpTx)> {
            let _ = (umem, bind);
            Err(unsupported())
        }

        /// Makes the kernel look at the tx ring (`sendto` with no data): `Ok(None)` when it stopped
        /// before the ring was empty, because the completion ring is full or more remains: take the
        /// completions and kick again. Needed when [`XdpTx::needs_kick`] says so.
        ///
        /// # Errors
        /// `ENETDOWN` while the link is down, and on some drivers for a zero-copy socket with no
        /// XDP program attached (`EINVAL` on others); `EBUSY` for a frame the device dropped (one
        /// longer than its MTU), which still completes; `ENOBUFS`; `ENXIO`.
        fn xdp_kick_tx(&self, tx: &Self::XdpTx) -> io::Result<Option<()>> {
            let _ = tx;
            Err(unsupported())
        }

        /// Makes the driver look at the fill ring and deliver what has arrived (`recvfrom` with no
        /// buffer): `Ok(None)` when the driver was busy. Needed when [`XdpRx::needs_kick`] says so;
        /// with the busy-poll options set on the socket, it is also the call that runs the driver's
        /// receive code on the caller's CPU.
        ///
        /// # Errors
        /// `ENETDOWN` while the link is down; `ENOBUFS`; `ENXIO`; `EINVAL`.
        fn xdp_kick_rx(&self, rx: &Self::XdpRx) -> io::Result<Option<()>> {
            let _ = rx;
            Err(unsupported())
        }

        /// Returns an `AF_XDP` socket's counters (`XDP_STATISTICS`): its drops, which nothing else
        /// reports. Takes either half, or a library's borrowed descriptor.
        ///
        /// # Errors
        /// `InvalidInput` for a socket that is not `AF_XDP` (the kernel's `EOPNOTSUPP` or
        /// `ENOPROTOOPT`, kept inside).
        fn xdp_statistics(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<XdpStatistics> {
            let _ = s;
            Err(unsupported())
        }

        /// Returns what a bound `AF_XDP` socket reports about itself (`XDP_OPTIONS`): whether
        /// zero-copy was granted. Takes either half, or a library's borrowed descriptor.
        ///
        /// # Errors
        /// `InvalidInput` for a socket that is not `AF_XDP` (the kernel's `EOPNOTSUPP` or
        /// `ENOPROTOOPT`, kept inside).
        fn xdp_options(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<XdpOptions> {
            let _ = s;
            Err(unsupported())
        }
    };
}

pub(super) use xdp_calls;
