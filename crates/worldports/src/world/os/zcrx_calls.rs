//! `Os`'s zero-copy receive calls, which exist only on a single-issuer ring: an interface queue
//! registered with its area, a lent buffer's bytes, and the buffer given back.

/// Expands to `Os`'s zero-copy receive calls. Each answers `Unsupported` on a part that does not
/// serve them.
macro_rules! zcrx_calls {
    () => {
        // ------------------------------------------------------------------ zero-copy receive

        fallible! {
            /// Registers receive queue `cfg.rxq` of interface `cfg.ifindex` with `ring` for
            /// zero-copy receives (`IORING_REGISTER_ZCRX_IFQ`), with the `len` bytes at `area` as
            /// the memory the card writes payloads into, and a refill ring of
            /// `cfg.refill_entries` the ring maps itself; a
            /// [`RingOp::recv_zc`](crate::RingOp::recv_zc) names it.
            ///
            /// The queue is not given back when the ring's drop returns: the kernel tears it down
            /// from the ring's exit work once the ring's last reference goes, restarting the queue
            /// over the driver's own memory, and the card may write the area until then. The
            /// restart is seen in [`Net::netdev_queue_get`](crate::Net::netdev_queue_get): the
            /// queue's bindings no longer show `io_uring`.
            ///
            /// The card must split headers from payload (`ethtool -G <if> tcp-data-split on`),
            /// and the program steers its flows to the queue (`ethtool -N`) itself.
            ///
            /// # Safety
            ///
            /// The `len` bytes at `area` are page-aligned anonymous memory that stays mapped, and
            /// is never unmapped or remapped, until the ring is dropped: the safe
            /// [`Os::ring_zcrx_bytes`] reads lent buffers through `area` while the ring lives.
            /// The card may write it from the call until the kernel has restarted the queue after
            /// the ring's drop (for good if the ring is leaked), wherever no
            /// [`ZcrxBuf`](crate::ZcrxBuf) lends it. Until then no Rust reference points into it,
            /// and while the ring lives the caller reaches it only through
            /// [`Os::ring_zcrx_bytes`]. After the ring's drop, unmapping the area is sound at any
            /// time, because the kernel holds the pinned pages; what breaks the contract is a
            /// reference into the still-mapped area (a memory layer lending it on) before the
            /// restart.
            ///
            /// # Errors
            /// `PermissionDenied` (`EPERM`) without `CAP_NET_ADMIN`; `NotFound` (`ENODEV`) for an
            /// interface this namespace cannot see; `Unsupported` (`EOPNOTSUPP`) for a driver
            /// that cannot restart a queue over other memory; `InvalidInput` (`EINVAL`) with
            /// header split off, or an area not page-aligned; `ERANGE` for a queue past the
            /// interface's (`EOPNOTSUPP` where the driver names no DMA device for such a queue);
            /// `EEXIST` for a queue already bound; `ENOMEM` past the locked-memory limit (the area
            /// is charged as `io_uring` registrations are); `PermissionDenied` with
            /// [`OtherIssuer`](crate::OtherIssuer) off the ring's thread; `Forked` in a forked
            /// child; as `io_uring_register(2)` and `mmap(2)`.
            #[expect(unsafe_code, reason = "a contract: the registration arms a card to write the area")]
            unsafe fn ring_zcrx_register(&self, ring: &mut Self::Ring<SingleIssuer>, cfg: &ZcrxConfig, area: NonNull<u8>, len: usize) -> io::Result<ZcrxQueue>;
            /// Registers a zero-copy receive queue as [`Os::ring_zcrx_register`] does, with
            /// dma-buf `buf` as its area (`IORING_ZCRX_AREA_DMABUF`): device memory the host may
            /// never map. [`Os::ring_zcrx_bytes`] refuses its buffers; the program moves their
            /// bytes on with the device that owns the memory.
            ///
            /// # Safety
            ///
            /// From the call until the kernel has restarted the queue after the ring's drop (as
            /// [`Os::ring_zcrx_register`] says), the card may write any of the dma-buf's memory
            /// that no [`ZcrxBuf`](crate::ZcrxBuf) lends; no Rust reference points into that
            /// memory meanwhile, through any mapping of the dma-buf or of the memory it was made
            /// from (a udmabuf's memfd). Unmapping such a mapping is sound at any time: the
            /// kernel holds the buffer, and the ring never reads through a mapping of it.
            ///
            /// # Errors
            /// As [`Os::ring_zcrx_register`].
            #[expect(unsafe_code, reason = "a contract: the registration arms a card to write the dma-buf")]
            unsafe fn ring_zcrx_register_dma_buf<F: AsDescriptor<Self>, K>(&self, ring: &mut Self::Ring<SingleIssuer>, cfg: &ZcrxConfig, buf: &DmaBuf<F, K>) -> io::Result<ZcrxQueue>;
        }

        /// Returns the bytes of `buf`, a piece of its queue's area the card wrote and a receive
        /// lent, borrowed until the buffer is given back.
        ///
        /// # Errors
        /// `InvalidInput` for a buffer of another ring, or of a queue whose area is a dma-buf
        /// (no host view); `PermissionDenied` with [`OtherIssuer`](crate::OtherIssuer) off the
        /// ring's thread; `Forked` in a forked child.
        fn ring_zcrx_bytes<'r>(&self, ring: &'r Self::Ring<SingleIssuer>, buf: &'r ZcrxBuf) -> io::Result<&'r [u8]> {
            let _ = (ring, buf);
            Err(unsupported())
        }

        /// Gives `buf` back to its queue's refill ring, after which the card may write its bytes
        /// again. The kernel reads the refill ring at the queue's next receive.
        ///
        /// # Errors
        /// `InvalidInput` for a buffer of another ring; `WouldBlock` with the refill ring full
        /// (more buffers out than it holds); `PermissionDenied` with
        /// [`OtherIssuer`](crate::OtherIssuer) off the ring's thread; `Forked` in a forked child.
        /// Each hands the buffer back.
        fn ring_zcrx_refill(&self, ring: &mut Self::Ring<SingleIssuer>, buf: ZcrxBuf) -> Result<(), HandBackError<ZcrxBuf>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: buf })
        }
    };
}

pub(super) use zcrx_calls;
