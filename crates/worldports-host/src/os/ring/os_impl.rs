//! `LibcOs`'s ring calls, as one block of its `Os` implementation: each announces itself and
//! forwards to the ring's own modules.

/// Expands to the ring calls of `LibcOs`'s `Os` implementation.
macro_rules! ring_impl {
    () => {
        #[track_caller]
        fn ring_setup(&self, cfg: RingConfig) -> io::Result<LibcRing<K>> {
            typed!(self, RingSetup, ("{cfg:?}"), self.ring_made(&cfg, Made::Shared).map(LibcRing::of))
        }
        #[track_caller]
        fn ring_setup_single_issuer(&self, cfg: RingConfig) -> io::Result<LibcRing<K, SingleIssuer>> {
            typed!(self, RingSetupSingleIssuer, ("{cfg:?}"), self.ring_made(&cfg, Made::Single).map(LibcRing::of))
        }
        #[track_caller]
        fn ring_setup_polled(&self, cfg: RingConfig) -> io::Result<LibcRing<K, Polled>> {
            typed!(self, RingSetupPolled, ("{cfg:?}"), self.ring_made(&cfg, Made::Polled).map(LibcRing::of))
        }
        #[track_caller]
        fn ring_register<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile<I>> {
            typed!(self, RingRegister, ("{}", fd.as_descriptor()), self.ring_registered(&mut ring.core, fd))
        }
        #[track_caller]
        fn ring_unregister<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, file: FixedFile<I>) -> Result<(), HandBackError<FixedFile<I>>> {
            let named = ring.core.identity.read_fixed_file(&file).ok();
            typed!(@given self, RingUnregister, file, ("{named:?}"), self.ring_unregistered(&mut ring.core, file))
        }
        #[track_caller]
        unsafe fn ring_register_buffer<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, addr: NonNull<u8>, len: usize) -> io::Result<BufferIndex> {
            // SAFETY: the caller's contract, which is `ring_buffer_registered`'s.
            typed!(self, RingRegisterBuffer, ("{addr:p} {len} bytes"), unsafe { self.ring_buffer_registered(&mut ring.core, addr, len) })
        }
        #[track_caller]
        fn ring_unregister_buffer<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, buffer: BufferIndex) -> Result<BufferRelease, HandBackError<BufferIndex>> {
            let named = ring.core.identity.read_buffer(&buffer).ok();
            typed!(@given self, RingUnregisterBuffer, buffer, ("{named:?}"), self.ring_buffer_unregistered(&mut ring.core, buffer))
        }
        #[inline]
        #[track_caller]
        fn ring_recv_group<I: RingIssuer>(&self, ring: &LibcRing<K, I>) -> io::Result<Group> {
            typed!(self, RingRecvGroup, ("{ring:?}"), Self::ring_group(&ring.core))
        }
        #[track_caller]
        fn ring_new_recv_group<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, slots: u32) -> io::Result<Group> {
            typed!(self, RingNewRecvGroup, ("{slots} slots"), self.ring_grouped(&mut ring.core, slots))
        }
        #[inline]
        #[track_caller]
        fn ring_take_slot<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>) -> io::Result<Option<Slot<I>>> {
            typed!(self, RingTakeSlot, (""), Self::ring_lent(&mut ring.core))
        }
        #[inline]
        #[track_caller]
        fn ring_fill<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, slot: &mut Slot<I>, bytes: &[u8]) -> io::Result<usize> {
            typed!(self, RingFill, ("{slot:?} {} bytes", bytes.len()), Self::ring_filled(&mut ring.core, slot, 0, bytes, false))
        }
        #[inline]
        #[track_caller]
        fn ring_fill_at<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, slot: &mut Slot<I>, at: usize, bytes: &[u8]) -> io::Result<usize> {
            typed!(self, RingFillAt, ("{slot:?} {at} {} bytes", bytes.len()), Self::ring_filled(&mut ring.core, slot, at, bytes, true))
        }
        #[inline]
        #[track_caller]
        fn ring_set_len<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, slot: &mut Slot<I>, len: usize) -> io::Result<()> {
            typed!(self, RingSetLen, ("{slot:?} {len}"), Self::ring_len_set(&mut ring.core, slot, len))
        }
        #[inline]
        #[track_caller]
        fn ring_slot_bytes_mut<'r, I: RingIssuer>(&self, ring: &'r mut LibcRing<K, I>, slot: &Slot<I>) -> io::Result<&'r mut [u8]> {
            typed!(self, RingSlotBytesMut, ("{slot:?}"), Self::ring_bytes(&mut ring.core, slot))
        }
        #[inline]
        #[track_caller]
        fn ring_give_back<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, slot: Slot<I>) -> Result<(), HandBackError<Slot<I>>> {
            let named = ring.core.identity.read_slot(&slot).ok();
            typed!(@given self, RingGiveBack, slot, ("{named:?}"), Self::ring_given_back(&mut ring.core, slot))
        }
        #[inline]
        #[track_caller]
        fn ring_stats<I: RingIssuer>(&self, ring: &LibcRing<K, I>) -> io::Result<RingStats> {
            typed!(self, RingStats, (""), Self::ring_counted(&ring.core))
        }
        #[inline]
        #[track_caller]
        fn ring_buffer_released<I: RingIssuer>(&self, ring: &LibcRing<K, I>, release: BufferRelease) -> io::Result<bool> {
            typed!(self, RingBufferReleased, ("{release:?}"), Self::ring_release_read(&ring.core, release))
        }
        #[track_caller]
        fn ring_released_buffers<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, out: &mut Vec<BufferRelease>) -> io::Result<usize> {
            typed!(self, RingReleasedBuffers, (""), Self::ring_releases_drained(&mut ring.core, out))
        }
        #[inline]
        #[track_caller]
        fn ring_push<'f, I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
            let token = op.token();
            typed!(@given self, RingPush, op, ("{token:?}"), self.ring_pushed(&mut ring.core, op))
        }
        #[inline]
        #[track_caller]
        fn ring_push_chain<'f, I: RingIssuer, const N: usize>(&self, ring: &mut LibcRing<K, I>, ops: [RingOp<'f, I>; N]) -> Result<(), HandBackError<[RingOp<'f, I>; N]>> {
            let first = ops.first().map(RingOp::token);
            typed!(@given self, RingPushChain, ops, ("{N} from {first:?}"), self.ring_chain_pushed(&mut ring.core, ops))
        }
        #[inline]
        #[track_caller]
        fn ring_push_or_submit<'f, I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
            let token = op.token();
            typed!(@given self, RingPushOrSubmit, op, ("{token:?}"), self.ring_pushed_or_submitted(&mut ring.core, op))
        }
        #[track_caller]
        unsafe fn ring_zcrx_register(&self, ring: &mut LibcRing<K, SingleIssuer>, cfg: &ZcrxConfig, area: NonNull<u8>, len: usize) -> io::Result<ZcrxQueue> {
            typed!(self, RingZcrxRegister, ("{cfg:?} {area:p} {len} bytes"), {
                // SAFETY: the caller's contract (`Os::ring_zcrx_register`'s `# Safety`), passed on.
                unsafe { self.zcrx_registered(&mut ring.core, cfg, ZcrxAreaRequest::Memory { addr: area, len }) }
            })
        }
        #[track_caller]
        unsafe fn ring_zcrx_register_dma_buf<F: AsDescriptor<Self>, L>(&self, ring: &mut LibcRing<K, SingleIssuer>, cfg: &ZcrxConfig, buf: &DmaBuf<F, L>) -> io::Result<ZcrxQueue> {
            let fd = buf.as_descriptor();
            typed!(self, RingZcrxRegisterDmaBuf, ("{cfg:?} {fd}"), {
                let area = ZcrxAreaRequest::DmaBuf {
                    fd: fd.fd()?.as_raw_fd(),
                    len: buf.size() as u64,
                };
                // SAFETY: the caller's contract (`Os::ring_zcrx_register_dma_buf`'s `# Safety`),
                // passed on; the descriptor is borrowed for the call.
                unsafe { self.zcrx_registered(&mut ring.core, cfg, area) }
            })
        }
        #[inline]
        #[track_caller]
        fn ring_zcrx_bytes<'r>(&self, ring: &'r LibcRing<K, SingleIssuer>, buf: &'r ZcrxBuf) -> io::Result<&'r [u8]> {
            typed!(self, RingZcrxBytes, ("{buf:?}"), Self::zcrx_bytes(&ring.core, buf))
        }
        #[inline]
        #[track_caller]
        fn ring_zcrx_refill(&self, ring: &mut LibcRing<K, SingleIssuer>, buf: ZcrxBuf) -> Result<(), HandBackError<ZcrxBuf>> {
            let named = format!("{buf:?}");
            typed!(@given self, RingZcrxRefill, buf, ("{named}"), Self::zcrx_refilled(&mut ring.core, buf))
        }
        #[inline]
        #[track_caller]
        fn nvme_identify(&self, fd: &impl AsDescriptor<Self>, cns: Cns) -> io::Result<IdentifyPage> {
            typed!(self, NvmeIdentify, ("{} {cns:?}", fd.as_descriptor()), { self.nvme_identified(fd.as_descriptor().fd()?, cns) })
        }
        #[inline]
        #[track_caller]
        fn nvme_namespace(&self, fd: &impl AsDescriptor<Self>) -> io::Result<NvmeNamespace> {
            typed!(self, NvmeNamespace, ("{}", fd.as_descriptor()), { self.nvme_namespace_of(fd.as_descriptor().fd()?) })
        }
        #[inline]
        #[track_caller]
        fn ring_submit<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>) -> io::Result<u32> {
            typed!(self, RingSubmit, (""), self.ring_submitted(&mut ring.core))
        }
        #[inline]
        #[track_caller]
        fn ring_enter_by<I: RingIssuer>(&self, ring: &mut LibcRing<K, I>, wait_for: u32, deadline: Timestamp) -> io::Result<Option<u32>> {
            typed!(self, RingEnterBy, ("{wait_for} by {deadline}"), self.ring_entered_by(&mut ring.core, wait_for, deadline))
        }
        #[expect(clippy::result_large_err, reason = "the refusal is the ring itself, by value; a close is never hot")]
        #[track_caller]
        fn ring_close<I: RingIssuer>(&self, ring: LibcRing<K, I>) -> Result<(), HandBackError<LibcRing<K, I>>> {
            let named = format!("{ring:?}");
            typed!(@given self, RingClose, ring, ("{named}"), self.ring_closed(ring, None))
        }
        #[expect(clippy::result_large_err, reason = "the refusal is the ring itself, by value; a close is never hot")]
        #[track_caller]
        fn ring_close_by<I: RingIssuer>(&self, ring: LibcRing<K, I>, deadline: Timestamp) -> Result<(), HandBackError<LibcRing<K, I>>> {
            let named = format!("{ring:?}");
            typed!(@given self, RingCloseBy, ring, ("{named} by {deadline}"), self.ring_closed(ring, Some(deadline)))
        }
        #[inline]
        #[track_caller]
        fn ring_next<'r, I: RingIssuer>(&self, ring: &'r mut LibcRing<K, I>) -> io::Result<Option<LibcCompletion<'r, K, I>>> {
            typed!(self, RingNext, (""), self.ring_reaped::<I>(&mut ring.core))
        }
    };
}

pub(in crate::os) use ring_impl;
