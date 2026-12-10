//! `LibcOs`'s ring calls, as one block of its `Os` implementation: each announces itself and
//! forwards to the ring's own modules.

/// Expands to the ring calls of `LibcOs`'s `Os` implementation.
macro_rules! ring_impl {
    () => {
        #[track_caller]
        fn ring_setup(&self, cfg: RingConfig) -> io::Result<LibcRing<K>> {
            typed!(self, RingSetup, ("{cfg:?}"), self.ring_made(&cfg))
        }
        #[track_caller]
        fn ring_register(&self, ring: &mut LibcRing<K>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile> {
            typed!(self, RingRegister, ("{}", fd.as_descriptor()), self.ring_registered(ring, fd))
        }
        #[track_caller]
        fn ring_unregister(&self, ring: &mut LibcRing<K>, file: FixedFile) -> Result<(), HandBackError<FixedFile>> {
            let named = ring.identity.read_fixed_file(&file).ok();
            typed!(@given self, RingUnregister, file, ("{named:?}"), self.ring_unregistered(ring, file))
        }
        #[inline]
        #[track_caller]
        fn ring_recv_group(&self, ring: &LibcRing<K>) -> io::Result<Group> {
            typed!(self, RingRecvGroup, ("{ring:?}"), Self::ring_group(ring))
        }
        #[track_caller]
        fn ring_new_recv_group(&self, ring: &mut LibcRing<K>, slots: u32) -> io::Result<Group> {
            typed!(self, RingNewRecvGroup, ("{slots} slots"), self.ring_grouped(ring, slots))
        }
        #[inline]
        #[track_caller]
        fn ring_take_slot(&self, ring: &mut LibcRing<K>) -> io::Result<Option<Slot>> {
            typed!(self, RingTakeSlot, (""), Self::ring_lent(ring))
        }
        #[inline]
        #[track_caller]
        fn ring_fill(&self, ring: &mut LibcRing<K>, slot: &mut Slot, bytes: &[u8]) -> io::Result<usize> {
            typed!(self, RingFill, ("{slot:?} {} bytes", bytes.len()), Self::ring_filled(ring, slot, 0, bytes, false))
        }
        #[inline]
        #[track_caller]
        fn ring_fill_at(&self, ring: &mut LibcRing<K>, slot: &mut Slot, at: usize, bytes: &[u8]) -> io::Result<usize> {
            typed!(self, RingFillAt, ("{slot:?} {at} {} bytes", bytes.len()), Self::ring_filled(ring, slot, at, bytes, true))
        }
        #[inline]
        #[track_caller]
        fn ring_set_len(&self, ring: &mut LibcRing<K>, slot: &mut Slot, len: usize) -> io::Result<()> {
            typed!(self, RingSetLen, ("{slot:?} {len}"), Self::ring_len_set(ring, slot, len))
        }
        #[inline]
        #[track_caller]
        fn ring_slot_bytes_mut<'r>(&self, ring: &'r mut LibcRing<K>, slot: &Slot) -> io::Result<&'r mut [u8]> {
            typed!(self, RingSlotBytesMut, ("{slot:?}"), Self::ring_bytes(ring, slot))
        }
        #[inline]
        #[track_caller]
        fn ring_give_back(&self, ring: &mut LibcRing<K>, slot: Slot) -> Result<(), HandBackError<Slot>> {
            let named = ring.identity.read_slot(&slot).ok();
            typed!(@given self, RingGiveBack, slot, ("{named:?}"), Self::ring_given_back(ring, slot))
        }
        #[inline]
        #[track_caller]
        fn ring_stats(&self, ring: &LibcRing<K>) -> io::Result<RingStats> {
            typed!(self, RingStats, (""), Self::ring_counted(ring))
        }
        #[inline]
        #[track_caller]
        fn ring_push<'f>(&self, ring: &mut LibcRing<K>, op: RingOp<'f>) -> Result<(), HandBackError<RingOp<'f>>> {
            let token = op.token();
            typed!(@given self, RingPush, op, ("{token:?}"), self.ring_pushed(ring, op))
        }
        #[inline]
        #[track_caller]
        fn ring_push_chain<'f, const N: usize>(&self, ring: &mut LibcRing<K>, ops: [RingOp<'f>; N]) -> Result<(), HandBackError<[RingOp<'f>; N]>> {
            let first = ops.first().map(RingOp::token);
            typed!(@given self, RingPushChain, ops, ("{N} from {first:?}"), self.ring_chain_pushed(ring, ops))
        }
        #[inline]
        #[track_caller]
        fn nvme_identify(&self, fd: &impl AsDescriptor<Self>, cns: Cns) -> io::Result<IdentifyPage> {
            typed!(self, NvmeIdentify, ("{} {cns:?}", fd.as_descriptor()), self.nvme_identified(fd.as_descriptor().fd()?, cns))
        }
        #[inline]
        #[track_caller]
        fn nvme_namespace(&self, fd: &impl AsDescriptor<Self>) -> io::Result<NvmeNamespace> {
            typed!(self, NvmeNamespace, ("{}", fd.as_descriptor()), self.nvme_namespace_of(fd.as_descriptor().fd()?))
        }
        #[inline]
        fn ring_submit(&self, ring: &mut LibcRing<K>) -> io::Result<u32> {
            self.ring_submitted(ring)
        }
        #[inline]
        fn ring_enter_by(&self, ring: &mut LibcRing<K>, wait_for: u32, deadline: Timestamp) -> io::Result<Option<u32>> {
            self.ring_entered_by(ring, wait_for, deadline)
        }
        #[inline]
        #[track_caller]
        fn ring_next<'r>(&self, ring: &'r mut LibcRing<K>) -> io::Result<Option<LibcCompletion<'r, K>>> {
            typed!(self, RingNext, (""), self.ring_reaped(ring))
        }
    };
}

pub(in crate::os) use ring_impl;
