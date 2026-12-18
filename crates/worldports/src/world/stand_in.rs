//! The stand-ins: a do-nothing part for each part a world may not have, and `Never`, the resource
//! none of them can make.
//!
//! The rule is one: a stand-in refuses with `Unsupported` where a call can fail, and answers
//! empty where it cannot.

use core::{
    convert::Infallible,
    ffi::c_void,
    fmt,
    num::NonZeroUsize,
    ops::Range,
    ptr::NonNull,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, PipeReader, PipeWriter},
    net::{TcpListener, TcpStream, UdpSocket},
    os::unix::net::{UnixDatagram, UnixListener, UnixStream},
    path::{Path, PathBuf},
};

use super::{Arch, CpuFeatures};
use super::{
    AsDescriptor, AsPidfd, AsSocket, Descriptors, Env, Fd, ForkGuard, Fs, Leak, Library, LibraryFd, LoadedObject, Loader, Mapped, Mapping, Net, NoProcesses, NoThreads, Os, Pid, Reach, Scheduled, Shm,
    ShmRegion, Threads, loader::Issuer,
};
use super::{Completion, FixedFile, NvmeCompletion, Pgid, Pthread, Readiness, RecvMeta, RingIssuer, Slot, Tid, Token, WaitEnd, Watched};
use crate::{Timestamp, WallClockId, WallTime};

/// The resource a stand-in names and never makes: it has no value, so every method on it is
/// unreachable.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Never(Infallible);

impl Never {
    /// Answers anything: a `Never` does not exist, so this is never called.
    pub(crate) const fn absurd<T>(&self) -> T {
        match self.0 {}
    }
}

impl fmt::Debug for Never {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.absurd()
    }
}

impl Leak for Never {}
impl Fd for Never {}

impl<P: Descriptors + ?Sized> AsSocket<P> for Never {}

impl<P: Descriptors + ?Sized> AsPidfd<P> for Never {}

impl<P: Descriptors + ?Sized> AsDescriptor<P> for Never {
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        self.absurd()
    }
}

impl<I: RingIssuer> Completion<I> for Never {
    fn token(&self) -> Token {
        self.absurd()
    }
    fn result(&self) -> io::Result<usize> {
        self.absurd()
    }
    fn bytes(&self) -> &[u8] {
        self.absurd()
    }
    fn meta(&self) -> Option<&RecvMeta> {
        self.absurd()
    }
    fn readiness(&self) -> Option<Readiness> {
        self.absurd()
    }
    fn nvme(&self) -> Option<NvmeCompletion> {
        self.absurd()
    }
    fn more(&self) -> bool {
        self.absurd()
    }
    fn no_buffers(&self) -> bool {
        self.absurd()
    }
    fn take_slot(&mut self) -> Option<Slot<I>> {
        self.absurd()
    }
    fn take_fixed_file(&mut self) -> Option<FixedFile<I>> {
        self.absurd()
    }
}

// SAFETY: there is no value of `Never`, so no run to keep mapped.
#[expect(unsafe_code, reason = "an `unsafe` marker on a type with no value")]
unsafe impl Mapped for Never {}

impl Mapping for Never {
    fn as_ptr(&self) -> *mut u8 {
        self.absurd()
    }

    fn len(&self) -> usize {
        self.absurd()
    }

    #[expect(unsafe_code, reason = "the contract's unsafe method, unreachable on `Never`")]
    unsafe fn zero(&self, _range: Range<usize>) {
        self.absurd()
    }
}

impl ShmRegion for Never {
    fn as_ptr(&self) -> *mut u8 {
        self.absurd()
    }

    fn len(&self) -> usize {
        self.absurd()
    }
}

/// Implements `Descriptors` (with `()` as the descriptor) and `Scheduled` by every `Threads`.
macro_rules! stand_in {
    ($($part:ident),*) => {$(
        impl Descriptors for $part {
            type Descriptor<'a> = ();
            fn library_descriptor(_: &LibraryFd<'_>) {}
        }
        impl<T: Threads> Scheduled<T> for $part {}
    )*};
}

stand_in!(NoFs, NoShm, NoNet);

impl Descriptors for NoOs {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

/// `NoOs` answers a wait at once from the word, which is right only where no other thread can
/// store it: it is scheduled by `NoThreads` alone. Beside a simulated `Threads` that runs one
/// thread at a time, another thread still runs between two turns and stores the word, so the
/// at-once answer would end a `cached_by` before its deadline.
impl Scheduled<NoThreads> for NoOs {}

/// The files of a world with none: every call answers `Unsupported`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoFs;

impl Fs for NoFs {
    type File = Never;
    type Dir = Never;
    #[expect(unsafe_code, reason = "the claim of \"simulated\" is a promise")]
    fn reach(&self) -> Reach {
        // SAFETY: `NoFs` refuses every call, so none reaches a device.
        unsafe { Reach::simulated_by::<Self>() }
    }
}

/// The architecture this build runs on.
#[cfg(target_arch = "x86_64")]
const NATIVE: Arch = Arch::X86_64;
/// The architecture this build runs on.
#[cfg(target_arch = "aarch64")]
const NATIVE: Arch = Arch::Aarch64;

/// The network of a world with none: every call answers `Unsupported`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoNet;

impl Net for NoNet {
    type TcpStream = Never;
    type TcpListener = Never;
    type UdpSocket = Never;
    type UnixStream = Never;
    type Lookup = Never;
    type UnixStreamListener = Never;
    type UnixSeqpacket = Never;
    type UnixSeqpacketListener = Never;
    type ReceivedFd = Never;
    type ReceivedSocket = Never;
    type Phc = Never;
    type XdpUmem = Never;
    type XdpRx = Never;
    type XdpTx = Never;

    /// The anchor: no socket of this part exists, so no wait reads it.
    fn now(&self) -> Timestamp {
        Timestamp::ZERO
    }
}

/// std's files, sockets and pipes are descriptors of the stand-ins a world of real parts may take
/// alone (`NoNet`, `NoProcesses`, `NoFs`, `NoOs`), with no impl of its own. The raw descriptor
/// types are not: the contract's signatures name none.
macro_rules! std_descriptors {
    ($part:ty; $($res:ty),*) => {$(
        impl AsDescriptor<$part> for $res {
            #[inline]
            fn as_descriptor(&self) {}
        }
    )*};
}

std_descriptors!(NoNet; File, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter);
std_descriptors!(NoProcesses; File, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter);
std_descriptors!(NoFs; File, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter);
std_descriptors!(NoOs; File, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter);

/// The environment of a world with none: no variables, no arguments, and `/` as the current
/// directory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoEnv;

impl Env for NoEnv {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }

    fn var_os(&self, _key: &str) -> Option<OsString> {
        None
    }

    fn vars(&self) -> Vec<(OsString, OsString)> {
        Vec::new()
    }

    fn current_dir(&self) -> io::Result<PathBuf> {
        Ok(Path::new("/").to_path_buf())
    }
}

impl<T: Threads> Scheduled<T> for NoEnv {}

/// The system calls of a world with none: every call that can fail answers `Unsupported`, and
/// its resources are [`Never`].
///
/// The calls that cannot fail answer a machine of one process that does nothing: the IDs are 1,
/// the user `nobody` (65534, so no privileged path opens), the wall clock the epoch, pages
/// 4096 bytes and no CPU features. A wait never blocks, since no other thread can wake it: it
/// answers at once from the word. Its fork guard never reports a fork: a world on it starts no
/// worker.
///
/// A simulator gives its world an `Os` whose futex waits and spins block in its scheduler, so a
/// `cached_by` waits while another thread runs `init`: `NoOs` answers them at once and is right
/// only where no other thread can store the word, as beside `NoThreads`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoOs;

impl ForkGuard for NoOs {
    fn is_forked(&self) -> bool {
        false
    }
}

impl Os for NoOs {
    type Mapping = Never;
    type Fd = Never;
    type Pidfd = Never;
    type Poller = Never;
    type Ring<I: RingIssuer> = Never;
    type Completion<'r, I: RingIssuer> = Never;
    type ForkGuard = Self;

    fn clock_gettime(&self, _clock: WallClockId) -> WallTime {
        WallTime::EPOCH
    }

    fn getpid(&self) -> Pid {
        ONE
    }

    fn getppid(&self) -> Pid {
        ONE
    }

    fn gettid(&self) -> Tid {
        Tid::from_raw(1).unwrap_or_else(|| unreachable!("1 is an ID"))
    }

    fn getpgrp(&self) -> Pgid {
        Pgid::from_raw(1).unwrap_or_else(|| unreachable!("1 is an ID"))
    }

    fn pthread_self(&self) -> Pthread {
        Pthread::new(1)
    }

    fn geteuid(&self) -> u32 {
        NOBODY
    }

    fn getuid(&self) -> u32 {
        NOBODY
    }

    fn page_size(&self) -> NonZeroUsize {
        NonZeroUsize::new(4096).unwrap_or_else(|| unreachable!("4096 is not 0"))
    }

    fn cpu_features(&self) -> CpuFeatures {
        CpuFeatures::empty(NATIVE)
    }

    fn futex_wait_by(&self, word: &AtomicU32, expected: u32, _deadline: Timestamp) -> Option<WaitEnd> {
        (word.load(Ordering::Acquire) != expected).then_some(WaitEnd::Changed)
    }

    fn futex_wake(&self, _word: &AtomicU32, _n: u32) -> u32 {
        0
    }

    fn spin_wait_by(&self, word: &AtomicU32, expected: u32, _deadline: Timestamp) -> Option<u32> {
        Some(word.load(Ordering::Acquire)).filter(|&v| v != expected)
    }

    fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, _deadline: Timestamp) -> Option<u64> {
        Some(word.load(Ordering::Acquire)).filter(|&v| v != expected)
    }

    fn spin_until_by<T>(&self, _watch: &[Watched<'_>], _deadline: Timestamp, mut done: impl FnMut() -> Option<T>) -> Option<T> {
        done()
    }

    fn fork_guard(&self) -> Self {
        Self
    }
}

/// The one process and its parent, in [`NoOs`]'s answers.
const ONE: Pid = match Pid::from_raw(1) {
    Some(p) => p,
    None => unreachable!(),
};

/// The user `nobody`, in [`NoOs`]'s answers.
const NOBODY: u32 = 65_534;

/// The shared memory of a world with none: every call answers `Unsupported`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoShm;

impl Shm for NoShm {
    type Region = Never;
}

/// The dynamic linker of a world with none: it finds nothing and loads nothing. Its one token
/// is the main program's, which names no symbol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoLoader;

// SAFETY: the loader answers no definition (`None` from every lookup), so the promises about the
// definitions it answers hold vacuously, and the token it makes names no library to load.
#[expect(unsafe_code, reason = "the contract's own stand-in implements its unsafe trait")]
unsafe impl Loader for NoLoader {
    fn issuer(&self) -> Issuer {
        Issuer::STAND_IN
    }

    fn main_program(&self) -> Library {
        Library::new(0, Issuer::STAND_IN)
    }

    fn object_of(&self, lib: Library) -> LoadedObject {
        LoadedObject::new(lib.raw(), Issuer::STAND_IN, None)
    }

    fn is_undefined_at(&self, _addr: NonNull<c_void>) -> bool {
        false
    }
}

impl<T: Threads> Scheduled<T> for NoLoader {}
