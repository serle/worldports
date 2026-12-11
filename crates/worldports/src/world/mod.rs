//! The world: every door from a program to the outside, as one value `W: World`.
//!
//! The module is private: its items are reached through the crate root only.
//!
//! ```compile_fail,E0603
//! use worldports::world::World;
//! ```

mod cells;
mod descriptor;
mod endpoint;
mod env;
mod flags;
mod fork;
mod fs;
mod fs_io;
mod hand_back;
mod loader;
mod net;
mod open_options;
mod os;
mod processes;
mod random;
mod reach;
mod ring;
mod shm;
mod signals;
mod site;
mod stand_in;
mod storage;
mod tables;
mod threads;

use core::any::Any;
use std::{mem, net::SocketAddr};

pub(crate) use self::os::unsupported;
pub use self::os::{Arch, CpuFeature, CpuFeatures, ForeignFeature, UnknownFeature};
pub use self::{
    cells::{CellScope, Cells, MAX_NESTED_INITS, PerProcess, PerWorld, WorldCell, enter_forked_child, shares_process_values},
    descriptor::{AsDescriptor, AsPidfd, AsSocket, Descriptors, LibraryFd},
    endpoint::{CallError, Endpoint, LiveEndpoint, LiveStore, Port, Store, StoreError, Table},
    env::Env,
    flags::{FallocateFlags, FileHandle, FlockOp, LoadFlags, LockKind, OfdLock, StatFlags, Statx, StatxMask, UnlinkFlags, XattrFlags, makedev},
    fork::{ChildSafe, ForkGuard, Forked},
    fs::{DirEntry, FileId, FileKind, Fs, Metadata, StatFs},
    fs_io::{FileReader, FileWriter},
    hand_back::{Discard, HandBackError},
    loader::{Issuer, Library, LoadFailure, LoadedObject, Loader},
    net::{
        Dcb, DcbApp, DcbEts, DcbPfc, Ecn, EthtoolChannels, EthtoolDrvInfo, EthtoolRingParam, EthtoolTsInfo, Interface, InterfaceAddr, IpFamily, Link, MtuDiscover, Net, NetAddr, NetStats, OperState,
        PhcOffset, PhcTime, RdmaDev, RdmaPort, RdmaSys, RecvMeta, RecvMsg, SendMeta, SendMsg, Shutdown, SockInfo, SockOpt, SocketDomain, SocketKind, SocketView, TcpInfo, TimestampFlags, TxStamp,
    },
    open_options::OpenOptions,
    os::{
        AccessMode, Advice, Cap, CapSet, CloneVm, CpuSet, DiscardAdvice, Event, EventfdFlags, ExitStatus, Fd, FdsTruncated, GetrandomFlags, Interest, IoasMapFlags, IommuOption, IovaRanges, MapFlags,
        Mapping, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, Os, PageCategories, PageRegion, PageScan, PageScanReport, Pgid, Pid, PollEntry,
        ProcessAdvice, Prot, Pthread, Readiness, Rlimit, RlimitResource, SchedPolicy, Seals, Signal, StatusFlag, StatusFlags, ThreadMemPolicy, ThreadStack, Tid, Token, Uname, UnknownSignal, Unmapped,
        WaitEnd, Watched,
    },
    processes::{ChildFd, ChildPipes, Command, CommandEnv, NoProcesses, ProcessGroup, Processes, Stdio, WorkerError, WorkerMain, WorkerRequest, WorkerStart},
    random::{NoRandom, Random, RandomStream},
    reach::{Reach, reaches_real_device},
    ring::{Cns, Completion, FixedFile, Group, IdentifyPage, NvmeCmd, NvmeCompletion, NvmeNamespace, OpKind, RingConfig, RingIdentity, RingOp, RingStats, Slot, SyncKind},
    shm::{PageSize, Shm, ShmRegion},
    signals::{AltStack, Disposition, MaskHow, NoSignals, SigAction, SigActionFlags, SigHandler, SignalSet, Signals},
    site::{
        At, Call, Point, Site, Sites, env as env_calls, fs as fs_calls, loader as loader_calls, net as net_calls, os as os_calls, processes as processes_calls, random as random_calls,
        shm as shm_calls, signals as signals_calls, threads as threads_calls,
    },
    stand_in::{Never, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoShm},
    storage::{EncryptionKey, EncryptionPolicy, FileFlags, FileTime, FileTimes, KeyStatus, RenameFlags, RwFlags, StatxAttributes, SyncRangeFlags},
    threads::{AtomicFlag, AtomicPointer, AtomicWord, CellId, NoBarrier, NoCondvar, NoJoinHandle, NoMutex, NoThread, NoThreads, Scheduled, Scheduler, Threads, Word, scheduler, set_scheduler},
};
use crate::{Clock, KernelTooOld, Timestamp};

/// A resource a part returns (a mapping, a region, a file, a directory, a descriptor) that its
/// owner may keep for the rest of the process on purpose: `resource.leak()`.
///
/// It is a method of the resource, not a part call, because the code that keeps one often runs in
/// a `Drop` with no world in scope. It is not `mem::forget` under another name: a world that
/// counts the resources still open at its end must tell a resource kept by design from one
/// leaked by mistake, so the keeping is a call it can see. The default forgets the resource; a
/// world that counts its resources overrides it to journal the keeping.
pub trait Leak: Sized {
    /// Keeps the resource (the memory mapped, the descriptor open) for the rest of the process.
    #[inline]
    fn leak(self) {
        mem::forget(self);
    }
}

impl Leak for std::fs::File {}

/// A world's file type: `FileOf<W>` names `<W::Fs as Fs>::File` in a field.
pub type FileOf<W> = <<W as World>::Fs as Fs>::File;
/// A world's directory type.
pub type DirOf<W> = <<W as World>::Fs as Fs>::Dir;
/// A world's mapping type.
pub type MappingOf<W> = <<W as World>::Os as Os>::Mapping;
/// A world's descriptor type, as `Os` hands one out (a memfd, a pidfd, a duplicate).
pub type FdOf<W> = <<W as World>::Os as Os>::Fd;
/// A world's shared-memory region type.
pub type RegionOf<W> = <<W as World>::Shm as Shm>::Region;
/// A world's poller, from `Os::poller_create`.
pub type PollerOf<W> = <<W as World>::Os as Os>::Poller;
/// A world's completion ring, from `Os::ring_setup`.
pub type RingOf<W> = <<W as World>::Os as Os>::Ring;
/// A world's process descriptor (a pidfd), from `Os::pidfd_open`.
pub type PidfdOf<W> = <<W as World>::Os as Os>::Pidfd;
/// A world's TCP connection.
pub type TcpOf<W> = <<W as World>::Net as Net>::TcpStream;
/// A world's TCP listener.
pub type TcpListenerOf<W> = <<W as World>::Net as Net>::TcpListener;
/// A world's UDP socket.
pub type UdpOf<W> = <<W as World>::Net as Net>::UdpSocket;
/// A world's Unix stream socket.
pub type UnixStreamOf<W> = <<W as World>::Net as Net>::UnixStream;
/// A world's Unix stream listener.
pub type UnixStreamListenerOf<W> = <<W as World>::Net as Net>::UnixStreamListener;
/// A world's Unix sequenced-packet socket.
pub type UnixSeqpacketOf<W> = <<W as World>::Net as Net>::UnixSeqpacket;
/// A world's Unix sequenced-packet listener.
pub type UnixSeqpacketListenerOf<W> = <<W as World>::Net as Net>::UnixSeqpacketListener;
/// A world's received descriptor, from `Net::recv_fds`.
pub type ReceivedFdOf<W> = <<W as World>::Net as Net>::ReceivedFd;
/// A world's received descriptor checked to be a socket.
pub type ReceivedSocketOf<W> = <<W as World>::Net as Net>::ReceivedSocket;
/// A world's fork guard: what a long-lived object keeps to know it is in a forked child.
pub type ForkGuardOf<W> = <<W as World>::Os as Os>::ForkGuard;
/// A world's atomic integer: `AtomicOf<W, u64>` (on `Host`, `AtomicU64`).
pub type AtomicOf<W, V> = <<W as World>::Threads as Threads>::Atomic<V>;
/// A world's atomic `bool`.
pub type AtomicBoolOf<W> = <<W as World>::Threads as Threads>::AtomicBool;
/// A world's atomic pointer.
pub type AtomicPtrOf<W, T> = <<W as World>::Threads as Threads>::AtomicPtr<T>;
/// A world's mutex.
pub type MutexOf<W, T> = <<W as World>::Threads as Threads>::Mutex<T>;
/// A world's held mutex.
pub type MutexGuardOf<'a, W, T> = <<W as World>::Threads as Threads>::MutexGuard<'a, T>;
/// A world's condition variable.
pub type CondvarOf<W> = <<W as World>::Threads as Threads>::Condvar;
/// A world's barrier.
pub type BarrierOf<W> = <<W as World>::Threads as Threads>::Barrier;
/// A world's started thread, to join.
pub type JoinHandleOf<W, R> = <<W as World>::Threads as Threads>::JoinHandle<R>;
/// A world's thread, to unpark.
pub type ThreadOf<W> = <<W as World>::Threads as Threads>::Thread;
/// A world's child process, from `Processes::spawn` or `Processes::fork_worker_by`.
pub type ChildOf<W> = <<W as World>::Processes as Processes>::Child;
/// A world's pipe read end (or its own standard input).
pub type PipeReaderOf<W> = <<W as World>::Processes as Processes>::PipeReader;
/// A world's pipe write end.
pub type PipeWriterOf<W> = <<W as World>::Processes as Processes>::PipeWriter;
/// A worker's copy of a descriptor its request passed.
pub type InheritedFdOf<W> = <<W as World>::Processes as Processes>::InheritedFd;
/// A world's subscription to a signal.
pub type SubscriptionOf<W> = <<W as World>::Signals as Signals>::Subscription;

/// Everything outside a program's own memory that it touches, as one value.
///
/// The clock, the files, the environment, the system calls, the network, child processes, signals,
/// shared memory, the dynamic loader, randomness, threads, and the program's own network services and
/// data stores.
///
/// A program stores one `w: W` at its root, with a production world as the default, and reaches
/// the outside only through it: `w.clock().now()`, `w.fs().read(path)`, `w.env().var(key)`.
/// Types below the root take `w: &impl World` per call, and a thread that outlives a call takes
/// `w.clone()`.
///
/// This crate is the contract only: every trait in it is open, and no signature chooses an
/// implementation. A world built on the real system, an in-memory double and a deterministic
/// simulator implement the same traits. Each part is its own handle (`Clone + Send + Sync`);
/// a world that keeps state shares it behind an `Arc`.
///
/// The bounds on the associated types say which resources cross between parts: a file can be
/// mapped or polled by the system calls, a descriptor the system calls make (a memfd) can be
/// made durable by the files, any of them can be sent over a Unix socket, and every socket can
/// be polled. Code generic over `W: World` gets them without a bound of its own.
///
/// ```
/// use worldports::prelude::*;
///
/// /// Reads which SPX feed a desk subscribes to.
/// struct Desk<W: World> {
///     w: W,
/// }
///
/// impl<W: World> Desk<W> {
///     fn feed(&self) -> String {
///         self.w.env().var("SPX_FEED").unwrap_or_else(|| "spx-top-of-book".to_owned())
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a world: it does not implement `World`",
    label = "a world names its clock, files, environment, system calls, network, processes, signals, shared memory, loader, randomness and threads"
)]
pub trait World: Clone + Send + Sync + 'static {
    /// The clock: reading time and sleeping.
    type Clock: Clock + Scheduled<Self::Threads>;
    /// The files: everything named by a path, open files and directories, durability, locks.
    type Fs: Fs<File: AsDescriptor<Self::Os> + AsDescriptor<Self::Net> + AsDescriptor<Self::Processes>, Dir: AsDescriptor<Self::Os>> + Scheduled<Self::Threads>;
    /// The environment variables.
    type Env: Env + Scheduled<Self::Threads>;
    /// The system calls: kernel objects other than file contents.
    type Os: Os<Fd: AsDescriptor<Self::Fs> + AsDescriptor<Self::Net> + AsDescriptor<Self::Processes>, Pidfd: AsPidfd<Self::Signals> + AsDescriptor<Self::Fs> + AsDescriptor<Self::Net>>
        + Scheduled<Self::Threads>;
    /// The network: sockets, the bytes they carry, their options, name lookups.
    type Net: Net<
            TcpStream: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
            TcpListener: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
            UdpSocket: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
            UnixStream: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
            UnixStreamListener: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
            UnixSeqpacket: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes> + AsDescriptor<Self::Fs>,
            UnixSeqpacketListener: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
            ReceivedFd: AsDescriptor<Self::Os> + AsDescriptor<Self::Fs>,
            ReceivedSocket: AsDescriptor<Self::Os> + AsDescriptor<Self::Processes>,
        > + Scheduled<Self::Threads>;
    /// The child processes: programs and workers, their pipes, and how they ended.
    type Processes: Processes<
            Child: AsDescriptor<Self::Os> + AsPidfd<Self::Signals> + AsDescriptor<Self::Net>,
            PipeReader: AsDescriptor<Self::Os> + AsDescriptor<Self::Net>,
            PipeWriter: AsDescriptor<Self::Os> + AsDescriptor<Self::Net>,
            InheritedFd: AsDescriptor<Self::Os> + AsDescriptor<Self::Net> + AsDescriptor<Self::Fs>,
        > + Scheduled<Self::Threads>;
    /// The signals: subscribing to them, and sending them.
    type Signals: Signals<Subscription: AsDescriptor<Self::Os>> + Scheduled<Self::Threads>;
    /// Named shared-memory regions.
    type Shm: Shm<Region: AsDescriptor<Self::Os> + AsDescriptor<Self::Fs> + AsDescriptor<Self::Net> + AsDescriptor<Self::Processes>> + Scheduled<Self::Threads>;
    /// The dynamic linker: `dlopen`, `dlsym`, the link map.
    type Loader: Loader + Scheduled<Self::Threads>;
    /// The randomness: `getrandom`, and the reproducible streams drawn from it.
    type Random: Random + Scheduled<Self::Threads>;
    /// The threads: starting, joining and parking them, the atomics and the locks. Every other
    /// part is `Scheduled` by it, so a part that blocks in the kernel never sits beside a
    /// simulated `Threads`.
    type Threads: Threads + Scheduled<Self::Threads>;
    /// The world's client for one network service the program declares.
    type Endpoint<P: Port>: Endpoint<P>;
    /// The world's client for one data store the program declares.
    type Store<T: Table>: Store<T>;

    /// Returns the clock, owned: clones share one timeline, so `let c = w.clock();` keeps it
    /// across an `await` or moves it into a thread.
    fn clock(&self) -> Self::Clock;

    /// Returns the files.
    fn fs(&self) -> &Self::Fs;

    /// Returns the environment.
    fn env(&self) -> &Self::Env;

    /// Returns the system calls.
    fn os(&self) -> &Self::Os;

    /// Returns the network.
    fn net(&self) -> &Self::Net;

    /// Returns the child processes.
    fn processes(&self) -> &Self::Processes;

    /// Returns the signals.
    fn signals(&self) -> &Self::Signals;

    /// Returns the shared memory.
    fn shm(&self) -> &Self::Shm;

    /// Returns the dynamic linker.
    fn loader(&self) -> &Self::Loader;

    /// Returns the randomness.
    fn random(&self) -> &Self::Random;

    /// Returns the threads.
    fn threads(&self) -> &Self::Threads;

    /// Returns a client for service `port` at `addr`, the address the program's configuration
    /// holds: `w.endpoint(Pricing, addr)`.
    fn endpoint<P: Port>(&self, port: P, addr: SocketAddr) -> Self::Endpoint<P>;

    /// Returns a client for data store `table` at `url`, the URL the program's configuration
    /// holds: `w.store(Positions, url)`.
    fn store<T: Table>(&self, table: T, url: &str) -> Self::Store<T>;

    /// Returns this world seen through `site`: `w.at(sites::SAVE).sync_all(&file)` is the call
    /// `w.fs().sync_all(&file)`, labelled so a test can fault or count it. The view has only the
    /// call the site was declared for; a world that ignores labels compiles it to the call itself.
    #[inline]
    fn at<C: Call>(&self, site: Site<C>) -> At<'_, Self, C> {
        At::new(self, site)
    }

    /// Called before a labelled call `call` (`fs.sync_all`) at site `site` (`quotes.save`). The
    /// default does nothing; a test world journals the call and fires a fault declared on the
    /// site. It is `#[track_caller]`: `Location::caller()` in an override names the program's
    /// line, not the contract's.
    #[inline(always)]
    #[track_caller]
    fn enter_site(&self, site: &'static str, call: &'static str) {
        let _ = (site, call);
    }

    /// Called after the labelled call returns, or unwinds. The default does nothing.
    #[inline(always)]
    #[track_caller]
    fn leave_site(&self) {}

    /// Called when the program reaches point `point`, with its payload if it has one. The default
    /// does nothing. It is `#[track_caller]`, as `enter_site` is.
    #[inline(always)]
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        let _ = (point, payload);
    }

    /// Returns `cell`'s value in this world, running `init` when the cell is empty: `None` only
    /// while another thread of the process is running `init` for that cell in this world. It
    /// never waits.
    ///
    /// A library that keeps a fact of the machine (a resolved symbol, a boot id) in a
    /// [`WorldCell`] reads it here, so each world keeps its own and a value computed through one
    /// world's parts never reaches another's. Every world forwards to its [`Cells`], passing
    /// itself: `Cells::PROCESS.cached(self, cell, init)` for the process's values,
    /// `self.cells.cached(self, cell, init)` for its own.
    ///
    /// `init` may call this world's parts, and `cached` for another cell. A look at the same cell
    /// from inside its own `init` panics; a value once handed out stays valid for the rest of the
    /// process, and a forked child keeps it.
    ///
    /// ```
    /// use worldports::{Threads, World, WorldCell};
    ///
    /// static LOT: WorldCell<u32> = WorldCell::new();
    ///
    /// fn spx_lot<W: World>(w: &W) -> u32 {
    ///     loop {
    ///         if let Some(lot) = w.cached(&LOT, || 100) {
    ///             return *lot;
    ///         }
    ///         w.threads().yield_now(); // another thread is building it
    ///     }
    /// }
    /// ```
    ///
    /// # Panics
    ///
    /// From inside the cell's own `init`, naming the type; past
    /// [`MAX_NESTED_INITS`] nested initialisers on one thread; and with `init`'s own panic, after
    /// leaving the cell empty.
    fn cached<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T>;

    /// Returns `cell`'s value in this world as [`World::cached`] does, waiting while another
    /// thread runs `init`: `None` only once `deadline` passes on the world's clock. Like every
    /// `_by` form it takes a last look at the deadline: a value published as the wait timed out
    /// is answered.
    ///
    /// The wait is the world's own [`Os::futex_wait_by`], so a simulated world's scheduler sees
    /// it.
    ///
    /// ```
    /// use worldports::{Timestamp, World, WorldCell};
    ///
    /// /// An SPX order book, built once per world.
    /// struct OrderBook(&'static str);
    ///
    /// static BOOK: WorldCell<OrderBook> = WorldCell::new();
    ///
    /// fn book<W: World>(w: &W, deadline: Timestamp) -> Result<&'static OrderBook, &'static str> {
    ///     w.cached_by(&BOOK, deadline, || OrderBook("SPX")).ok_or("the book is still being built")
    /// }
    /// ```
    ///
    /// # Panics
    ///
    /// As [`World::cached`].
    fn cached_by<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T>;

    /// Publishes `value` as `cell`'s value in this world unless one is published already, and
    /// returns the stored value.
    ///
    /// It always answers and never waits: a library that builds its value first (a gate built
    /// from a device scan) must not see "nothing yet" from a cell it is filling. An `init` running
    /// in another thread at that moment loses, and drops its own value.
    fn install<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, value: T) -> &'static T;

    /// Checks that the kernel this world runs on is Linux 7.0 or later.
    ///
    /// A program calls it once at startup to refuse an older kernel with a typed error. The
    /// default refuses nothing: a world that reaches no kernel has none to check. A world that
    /// runs on the real kernel, or declares one, overrides it with
    /// [`KernelVersion::check_release`](crate::KernelVersion::check_release).
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`] when the kernel is older than Linux 7.0, or names no version.
    #[inline]
    fn check_kernel(&self) -> Result<(), KernelTooOld> {
        Ok(())
    }
}
