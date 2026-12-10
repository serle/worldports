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
    Arch, CpuFeatures, Fd, ForkGuard, HandBackError, Leak, MapFlags, Mapping, MemfdFlags, Os, Pgid, Pid, Prot, Pthread, Tid, Timestamp, UnixSocket, Unmapped, WaitEnd, WallClockId, WallTime, Watched,
    Worker, WorkerExit,
};

use crate::{Token, descriptor::Open};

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

impl Drop for MemFd {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// A Unix-domain socket the bench made.
#[derive(Debug)]
pub struct MemSocket(Token);

impl MemSocket {
    pub(crate) const fn token(&self) -> Token {
        self.0
    }
}

impl Leak for MemSocket {}
impl UnixSocket for MemSocket {}

/// The bench's process never forks, so its guard never fires.
#[derive(Clone, Copy, Debug, Default)]
pub struct NeverForked;

impl ForkGuard for NeverForked {
    fn is_forked(&self) -> bool {
        false
    }
}

/// The bench starts no worker: `fork_worker` keeps the contract's default (`Unavailable`), so no
/// value of this type exists.
#[derive(Debug)]
pub enum NoWorker {}

impl NoWorker {
    pub(crate) const fn token(&self) -> Token {
        match *self {}
    }
}

impl Worker for NoWorker {
    fn pid(&self) -> Pid {
        match *self {}
    }

    fn wait(&self, _deadline: Option<Timestamp>) -> io::Result<Option<WorkerExit>> {
        match *self {}
    }

    fn output(&self) -> impl io::Read + use<'_> {
        match *self {}
        #[expect(unreachable_code, reason = "names the reader's type for an uninhabited worker")]
        io::empty()
    }
}

impl Os for MemOs {
    type Mapping = HeapMapping;
    type Fd = MemFd;
    type Pidfd = MemFd;
    type UnixSocket = MemSocket;
    type ForkGuard = NeverForked;
    type Worker = NoWorker;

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
