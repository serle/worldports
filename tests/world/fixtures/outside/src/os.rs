//! `MemOs`: the system calls a test reaches, answered in memory; every other call keeps the
//! contract's default (`ErrorKind::Unsupported`).

use std::{
    ffi::CStr,
    io,
    num::NonZeroUsize,
    ops::Range,
    process,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    thread,
};

use worldports::{
    Arch, AsDescriptor, CpuFeatures, Fd, FixedFile, ForkGuard, Group, HandBackError, IntoOwnedFd, IntoOwnedFdError, Leak, LendFd, MapFlags, Mapped, Mapping, MemfdFlags, Os, Pgid, Pid, Prot, Pthread,
    RingConfig, RingIssuer, RingOp, RingStats, Slot, Tid, Timestamp, Unmapped, WaitEnd, WallClockId, WallTime, Watched,
};

use crate::{
    Token,
    descriptor::Open,
    ring::{MemCompletion, MemRing},
};

/// The bench's system calls: anonymous memory and memfds on the heap, a process that never
/// forks, futex waits that end at once (a spurious wake, which the contract allows).
#[derive(Clone, Copy, Debug, Default)]
pub struct MemOs;

/// Anonymous memory on the heap: what `MemOs::mmap_anon` maps.
#[derive(Debug)]
pub struct HeapMapping {
    token: Token,
    bytes: Box<[AtomicU8]>,
}

impl HeapMapping {
    pub(crate) const fn token(&self) -> Token {
        self.token
    }
}

impl Leak for HeapMapping {}

// SAFETY: the run is this value's boxed bytes, which stay where they are until it is dropped,
// and it has no other handle.
#[expect(unsafe_code, reason = "the contract's marker for a mapping a device may hold")]
unsafe impl Mapped for HeapMapping {}

impl Mapping for HeapMapping {
    fn as_ptr(&self) -> *mut u8 {
        // An `AtomicU8` is a `u8` in an `UnsafeCell`: writes through the pointer are allowed.
        AtomicU8::as_ptr(self.bytes.first().unwrap_or(&ZERO))
    }

    fn len(&self) -> usize {
        self.bytes.len()
    }

    #[expect(unsafe_code, reason = "the contract's call is `unsafe`; this body needs no unsafe operation")]
    unsafe fn zero(&self, range: Range<usize>) {
        self.bytes[range].iter().for_each(|b| b.store(0, Ordering::Relaxed));
    }
}

/// The byte an empty mapping's pointer names.
static ZERO: AtomicU8 = AtomicU8::new(0);

/// A descriptor the bench made.
#[derive(Debug)]
pub struct MemFd(Token);

impl MemFd {
    pub(crate) const fn token(&self) -> Token {
        self.0
    }
}

impl Leak for MemFd {}
impl Fd for MemFd {}

/// A number of the bench's own table means nothing to real code: it lends none.
impl LendFd for MemFd {
    fn lend_fd(&self) -> io::Result<std::os::fd::BorrowedFd<'_>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The bench journals the close and counts the descriptor at its end: it gives none away.
impl IntoOwnedFd for MemFd {
    fn into_owned_fd(self) -> Result<std::os::fd::OwnedFd, IntoOwnedFdError<Self>> {
        Err(IntoOwnedFdError::new(self))
    }
}

impl Drop for MemFd {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// The bench's process never forks, so its guard never fires.
#[derive(Clone, Copy, Debug, Default)]
pub struct NeverForked;

impl ForkGuard for NeverForked {
    fn is_forked(&self) -> bool {
        false
    }
}

impl Os for MemOs {
    type Mapping = HeapMapping;
    type Fd = MemFd;
    type Pidfd = MemFd;
    type Poller = MemFd;
    type Ring<I: RingIssuer> = MemRing;
    type Completion<'r, I: RingIssuer> = MemCompletion<'r>;
    type ForkGuard = NeverForked;

    fn mmap_anon(&self, len: usize, _prot: Prot, _flags: MapFlags) -> io::Result<HeapMapping> {
        Ok(HeapMapping {
            token: Token::next(),
            bytes: (0..len).map(|_| AtomicU8::new(0)).collect(),
        })
    }

    fn munmap(&self, map: HeapMapping, range: Range<usize>) -> Result<Unmapped<HeapMapping>, HandBackError<HeapMapping>> {
        if range != (0..map.len()) {
            return Err(HandBackError {
                error: io::Error::from_raw_os_error(22),
                value: map,
            });
        }
        Ok(Unmapped { head: None, tail: None })
    }

    fn ring_setup(&self, cfg: RingConfig) -> io::Result<MemRing> {
        MemRing::new(&cfg, false)
    }

    fn ring_setup_polled(&self, cfg: RingConfig) -> io::Result<MemRing> {
        MemRing::new(&cfg, true)
    }

    fn ring_register<I: RingIssuer>(&self, ring: &mut MemRing, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile<I>> {
        ring.register(fd.as_descriptor())
    }

    fn ring_unregister<I: RingIssuer>(&self, ring: &mut MemRing, file: FixedFile<I>) -> Result<(), HandBackError<FixedFile<I>>> {
        ring.unregister(file)
    }

    fn ring_recv_group<I: RingIssuer>(&self, ring: &MemRing) -> io::Result<Group> {
        Ok(ring.group())
    }

    fn ring_take_slot<I: RingIssuer>(&self, ring: &mut MemRing) -> io::Result<Option<Slot<I>>> {
        Ok(ring.take_slot())
    }

    fn ring_fill<I: RingIssuer>(&self, ring: &mut MemRing, slot: &mut Slot<I>, bytes: &[u8]) -> io::Result<usize> {
        ring.fill(slot, 0, bytes, false)
    }

    fn ring_fill_at<I: RingIssuer>(&self, ring: &mut MemRing, slot: &mut Slot<I>, at: usize, bytes: &[u8]) -> io::Result<usize> {
        ring.fill(slot, at, bytes, true)
    }

    fn ring_give_back<I: RingIssuer>(&self, ring: &mut MemRing, slot: Slot<I>) -> Result<(), HandBackError<Slot<I>>> {
        ring.give_back(slot)
    }

    fn ring_stats<I: RingIssuer>(&self, ring: &MemRing) -> io::Result<RingStats> {
        Ok(ring.stats())
    }

    fn ring_push<'f, I: RingIssuer>(&self, ring: &mut MemRing, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
        ring.push([op]).map_err(|refused| {
            let [op] = refused.value;
            HandBackError { error: refused.error, value: op }
        })
    }

    fn ring_push_chain<'f, I: RingIssuer, const N: usize>(&self, ring: &mut MemRing, ops: [RingOp<'f, I>; N]) -> Result<(), HandBackError<[RingOp<'f, I>; N]>> {
        ring.push(ops)
    }

    fn ring_submit<I: RingIssuer>(&self, ring: &mut MemRing) -> io::Result<u32> {
        Ok(ring.submit())
    }

    /// The bench runs every operation at its submit, so a wait never waits: what is posted is
    /// all there will be until the next push.
    fn ring_enter_by<I: RingIssuer>(&self, ring: &mut MemRing, wait_for: u32, _deadline: Timestamp) -> io::Result<Option<u32>> {
        let n = ring.submit();
        Ok((ring.ready() >= wait_for as usize).then_some(n))
    }

    fn ring_next<'r, I: RingIssuer>(&self, ring: &'r mut MemRing) -> io::Result<Option<MemCompletion<'r>>> {
        Ok(ring.next())
    }

    /// The bench holds nothing it could not end at once, so a close never waits.
    fn ring_close<I: RingIssuer>(&self, ring: MemRing) -> Result<(), HandBackError<MemRing>> {
        drop(ring);
        Ok(())
    }

    fn ring_close_by<I: RingIssuer>(&self, ring: MemRing, _deadline: Timestamp) -> Result<(), HandBackError<MemRing>> {
        self.ring_close::<I>(ring)
    }

    fn memfd_create(&self, _name: &CStr, _flags: MemfdFlags) -> io::Result<MemFd> {
        Ok(MemFd(Token::open(Open::Anon(Arc::default()))))
    }

    fn clock_gettime(&self, _clock: WallClockId) -> WallTime {
        // The bench's calendar: 2026-12-09T14:30:00Z, whatever the machine's says.
        WallTime::from_unix_nanos(1_796_826_600_000_000_000)
    }

    fn getpid(&self) -> Pid {
        Pid::from_raw(i32::try_from(process::id()).unwrap_or(i32::MAX)).unwrap_or(Pid::INIT)
    }

    fn getppid(&self) -> Pid {
        Pid::INIT
    }

    fn gettid(&self) -> Tid {
        Tid::from_raw(self.getpid().as_raw()).unwrap_or_else(|| unreachable!("a PID is positive"))
    }

    fn getpgrp(&self) -> Pgid {
        Pgid::led_by(self.getpid())
    }

    fn page_size(&self) -> NonZeroUsize {
        NonZeroUsize::new(4096).unwrap_or(NonZeroUsize::MIN)
    }

    fn cpu_features(&self) -> CpuFeatures {
        CpuFeatures::empty(Arch::X86_64)
    }

    fn pthread_self(&self) -> Pthread {
        let id = format!("{:?}", thread::current().id());
        Pthread::new(id.bytes().filter(u8::is_ascii_digit).fold(0, |n, d| n * 10 + u64::from(d - b'0')))
    }

    fn geteuid(&self) -> u32 {
        1000
    }

    fn getuid(&self) -> u32 {
        1000
    }

    /// A bench has no other thread to wait for: an unchanged word is woken at once.
    fn futex_wait_by(&self, word: &AtomicU32, expected: u32, _deadline: Timestamp) -> Option<WaitEnd> {
        Some(if word.load(Ordering::Acquire) == expected { WaitEnd::Woken } else { WaitEnd::Changed })
    }

    /// A bench has no other thread to wait for: an unchanged word reads as the deadline reached.
    fn spin_wait_by(&self, word: &AtomicU32, expected: u32, _deadline: Timestamp) -> Option<u32> {
        Some(word.load(Ordering::Acquire)).filter(|v| *v != expected)
    }

    fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, _deadline: Timestamp) -> Option<u64> {
        Some(word.load(Ordering::Acquire)).filter(|v| *v != expected)
    }

    fn spin_until_by<T>(&self, _watch: &[Watched<'_>], _deadline: Timestamp, mut done: impl FnMut() -> Option<T>) -> Option<T> {
        done()
    }

    fn futex_wake(&self, _word: &AtomicU32, _n: u32) -> u32 {
        0
    }

    fn fork_guard(&self) -> NeverForked {
        NeverForked
    }
}
