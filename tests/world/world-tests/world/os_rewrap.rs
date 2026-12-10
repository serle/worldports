//! A part that wraps another part's `recv_fds`: it must make the inner cut its own, and
//! `conformance::fds_truncation` catches one that forwards the inner error unchanged.

use std::{
    ffi::CStr,
    fmt, io,
    num::NonZeroUsize,
    ops::Range,
    sync::atomic::{AtomicU32, AtomicU64},
};

use worldports::{
    AsDescriptor, CpuFeatures, Descriptors, Fd, FdsTruncated, HandBackError, Leak, MapFlags, MemfdFlags, Os, Pgid, Pid, Prot, Pthread, Scheduled, Threads, Tid, Timestamp, UnixSocket, Unmapped,
    WaitEnd, WallClockId, WallTime, Watched, Worker, WorkerExit,
    conformance::{CutIncoherence, fds_truncation},
    prelude::*,
};
use worldports_host::{Host, parts};

use crate::kernel::counted;

/// An `Os` forwarding to `O` with descriptor and socket types of its own, as a simulator over a
/// real kernel does. With `REWRAPS` it makes a cut `recv_fds` its own with
/// `FdsTruncated::rewrap`; without, it forwards the inner error unchanged.
#[derive(Clone, Debug)]
struct Wrapping<O, const REWRAPS: bool>(O);

/// A descriptor of the wrapping part: the inner part's, under the wrapper's type.
struct Own<O: Os>(O::Fd);

impl<O: Os> fmt::Debug for Own<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Own").field(&self.0).finish()
    }
}

impl<O: Os + 'static> Leak for Own<O> {}
impl<O: Os + 'static> Fd for Own<O> {}

/// A socket of the wrapping part.
struct OwnSocket<O: Os>(O::UnixSocket);

impl<O: Os> fmt::Debug for OwnSocket<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OwnSocket").field(&self.0).finish()
    }
}

impl<O: Os + 'static> Leak for OwnSocket<O> {}
impl<O: Os + 'static> UnixSocket for OwnSocket<O> {}

/// The wrapper starts no worker: `fork_worker` keeps the contract's default.
#[derive(Debug)]
enum NoWorker {}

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

impl<O: Os, const R: bool> Descriptors for Wrapping<O, R> {
    type Descriptor<'a>
        = O::Descriptor<'a>
    where
        Self: 'a;
}

impl<O: Os + 'static, const R: bool> AsDescriptor<Wrapping<O, R>> for Own<O> {
    fn as_descriptor(&self) -> O::Descriptor<'_> {
        self.0.as_descriptor()
    }
}

impl<O: Os, const R: bool> AsDescriptor<Wrapping<O, R>> for OwnSocket<O> {
    fn as_descriptor(&self) -> O::Descriptor<'_> {
        self.0.as_descriptor()
    }
}

impl<O: Os, const R: bool> AsDescriptor<Wrapping<O, R>> for NoWorker {
    fn as_descriptor(&self) -> O::Descriptor<'_> {
        match *self {}
    }
}

/// A resource named to the wrapper, passed on to the inner part.
struct Inner<'a, O: Os, const R: bool>(&'a dyn AsDescriptor<Wrapping<O, R>>);

impl<O: Os, const R: bool> AsDescriptor<O> for Inner<'_, O, R> {
    fn as_descriptor(&self) -> O::Descriptor<'_> {
        self.0.as_descriptor()
    }
}

impl<O: Os + Scheduled<T>, T: Threads, const REWRAPS: bool> Scheduled<T> for Wrapping<O, REWRAPS> {}

impl<O: Os + 'static, const REWRAPS: bool> Os for Wrapping<O, REWRAPS> {
    type Mapping = O::Mapping;
    type Fd = Own<O>;
    type Pidfd = Own<O>;
    type UnixSocket = OwnSocket<O>;
    type ForkGuard = O::ForkGuard;
    type Worker = NoWorker;

    fn mmap_anon(&self, len: usize, prot: Prot, flags: MapFlags) -> io::Result<O::Mapping> {
        self.0.mmap_anon(len, prot, flags)
    }

    fn munmap(&self, map: O::Mapping, range: Range<usize>) -> Result<Unmapped<O::Mapping>, HandBackError<O::Mapping>> {
        self.0.munmap(map, range)
    }

    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<Own<O>> {
        self.0.memfd_create(name, flags).map(Own)
    }

    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        self.0.clock_gettime(clock)
    }

    fn getpid(&self) -> Pid {
        self.0.getpid()
    }

    fn getppid(&self) -> Pid {
        self.0.getppid()
    }

    fn gettid(&self) -> Tid {
        self.0.gettid()
    }

    fn getpgrp(&self) -> Pgid {
        self.0.getpgrp()
    }

    fn page_size(&self) -> NonZeroUsize {
        self.0.page_size()
    }

    fn cpu_features(&self) -> CpuFeatures {
        self.0.cpu_features()
    }

    fn pthread_self(&self) -> Pthread {
        self.0.pthread_self()
    }

    fn geteuid(&self) -> u32 {
        self.0.geteuid()
    }

    fn getuid(&self) -> u32 {
        self.0.getuid()
    }

    fn futex_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd> {
        self.0.futex_wait_by(word, expected, deadline)
    }

    fn spin_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<u32> {
        self.0.spin_wait_by(word, expected, deadline)
    }

    fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, deadline: Timestamp) -> Option<u64> {
        self.0.spin_wait64_by(word, expected, deadline)
    }

    fn spin_until_by<T>(&self, watch: &[Watched<'_>], deadline: Timestamp, done: impl FnMut() -> Option<T>) -> Option<T> {
        self.0.spin_until_by(watch, deadline, done)
    }

    fn futex_wake(&self, word: &AtomicU32, n: u32) -> u32 {
        self.0.futex_wake(word, n)
    }

    fn fork_guard(&self) -> O::ForkGuard {
        self.0.fork_guard()
    }

    fn unix_pair(&self) -> io::Result<(OwnSocket<O>, OwnSocket<O>)> {
        self.0.unix_pair().map(|(a, b)| (OwnSocket(a), OwnSocket(b)))
    }

    fn send_fds(&self, socket: &OwnSocket<O>, fds: &[&dyn AsDescriptor<Self>], bytes: &[u8]) -> io::Result<usize> {
        let inner: Vec<Inner<'_, O, REWRAPS>> = fds.iter().map(|fd| Inner(*fd)).collect();
        let named: Vec<&dyn AsDescriptor<O>> = inner.iter().map(|fd| fd as &dyn AsDescriptor<O>).collect();
        self.0.send_fds(&socket.0, &named, bytes)
    }

    fn recv_fds(&self, socket: &OwnSocket<O>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<Own<O>>)> {
        let answer = self.0.recv_fds(&socket.0, buf, max_fds).map(|(n, fds)| (n, fds.into_iter().map(Own).collect()));
        if REWRAPS { answer.map_err(|e| FdsTruncated::rewrap(e, Own::<O>)) } else { answer }
    }
}

/// A wrapper that forwards the inner cut unchanged is caught: its error holds the inner part's
/// descriptors, which no caller downcasting by the wrapper's own `Fd` finds.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_wrapper_forwarding_the_inner_cut_is_caught() {
    let broken = fds_truncation(&Wrapping::<_, false>(*Host.os())).expect_err("the inner cut, forwarded");
    assert!(matches!(broken, CutIncoherence::NotOwn(_)), "{broken}");
    assert!(broken.to_string().contains("`FdsTruncated::rewrap`"), "{broken}");
}

/// A wrapper that rewraps the cut, and every world over the real kernel, answers it as its own.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_cut_is_the_answering_parts_own() {
    fds_truncation(&Wrapping::<_, true>(*Host.os())).expect("the wrapper's rewrapped cut");
    fds_truncation(Host.os()).expect("Host's cut");
    fds_truncation(parts! {}.os()).expect("a composed world's cut");
    fds_truncation(counted().os()).expect("the cut over a kernel");
}
