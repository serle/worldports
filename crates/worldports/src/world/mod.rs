//! The world: every door from a program to the outside, as one value `W: World`.
//!
//! The module is private: its items are reached through the crate root only.
//!
//! ```compile_fail,E0603
//! use worldports::world::World;
//! ```

mod booked;
mod cells;
mod crossing;
mod descriptor;
mod endpoint;
mod env;
mod errno;
mod facts;
mod flags;
mod fork;
mod fs;
mod fs_io;
mod hand_back;
mod lend;
mod library;
mod library_table;
mod loader;
mod local;
mod net;
mod open_options;
mod os;
mod processes;
mod random;
mod reach;
mod ring;
mod scheduled_os;
mod seams;
mod shm;
mod signals;
mod site;
mod stand_in;
mod storage;
mod tables;
mod threads;
mod typed_call;

use core::any::Any;
use std::{mem, net::SocketAddr};

pub(crate) use self::os::unsupported;
pub use self::os::{Arch, CpuFeature, CpuFeatures, ForeignFeature, UnknownFeature};
pub use self::{
    booked::Booked,
    cells::{CellScope, Cells, MAX_NESTED_INITS, PerProcess, PerWorld, WorldCell, enter_forked_child, shares_process_values},
    crossing::{IntoOwnedFd, IntoOwnedFdError, LendFd, ShareFds},
    descriptor::{AsDescriptor, AsPidfd, AsSocket, Descriptors, LibraryFd},
    endpoint::{CallError, Endpoint, LiveEndpoint, LiveStore, Port, Store, StoreError, Table},
    env::Env,
    errno::{NO_CODE, errno, errno_of, set_errno},
    flags::{FallocateFlags, FileHandle, FlockOp, LoadFlags, LockKind, OfdLock, StatFlags, Statx, StatxMask, UnlinkFlags, XattrFlags, makedev},
    fork::{ChildSafe, ForkGuard, Forked},
    fs::{DirEntry, FileId, FileKind, Fs, Metadata, StatFs},
    fs_io::{FileReader, FileWriter},
    hand_back::{Discard, HandBackError},
    lend::Lend,
    library::{ByCode, CannotFail, Convention, Handle, LibraryCall, LibraryCallExt, MinusOneErrno, NegatedErrno, NullErrno, PreparedCall, Stateless, is_part_name},
    library_table::{LibraryCalls, LibraryRow},
    loader::{Issuer, Library, LoadFailure, LoadedObject, Loader},
    local::LocalOnly,
    net::{
        Dcb, DcbApp, DcbEts, DcbPfc, DevlinkHandle, DevlinkInfo, DevlinkPort, DevlinkVersion, DevmemBinding, DevmemFragment, DevmemTokens, Ecn, EswitchMode, EthtoolChannels, EthtoolDrvInfo,
        EthtoolFeature, EthtoolRingSizes, EthtoolRings, EthtoolTsInfo, Frame, Frames, Interface, InterfaceAddr, IpFamily, Link, MtuDiscover, Net, NetAddr, NetStats, NetdevQueue, NetlinkRefusal,
        OperState, Outgoing, PeerCredentials, PhcOffset, PhcTime, PortFlavour, QueueBindings, QueueType, RdmaDev, RdmaPort, RdmaSys, Received, ReceivedFrame, RecvMeta, RecvMsg, SendFlags, SendMeta,
        SendMsg, Shutdown, SockInfo, SockOpt, SocketDomain, SocketKind, SocketView, TcpDataSplit, TcpInfo, TimestampFlags, TxReport, TxStamp, XdpBind, XdpCaps, XdpChunkSize, XdpDesc, XdpFeatures,
        XdpMode, XdpOptions, XdpRx, XdpRxMetadata, XdpStatistics, XdpTag, XdpTx, XdpUmem, XdpUmemConfig, XskFeatures, ZeroCopySends,
    },
    open_options::OpenOptions,
    os::{
        AccessMode, Advice, Cap, CapSet, CloneVm, CpuAccess, CpuSet, DescriptorKind, DeviceRegion, DflIrq, DflPortInfo, DiscardAdvice, DmaBuf, DmaBufInfo, Event, EventfdFlags, ExitStatus, Fd,
        FdsTruncated, GetrandomFlags, Interest, IoasMapFlags, IommuOption, IovaRanges, MapFlags, Mapped, Mapping, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags,
        MsyncFlags, NodeMask, OpaqueFd, Os, PageCategories, PageRegion, PageScan, PageScanReport, Pgid, Pid, Pins, PollEntry, ProcessAdvice, ProcessIdentity, Prot, Pthread, Readiness, RegionFlags,
        Register, RegisterWord, Rlimit, RlimitResource, SchedPolicy, Seals, Signal, StatusFlag, StatusFlags, SyncAccess, SyncFile, SyncFileInfo, Syncobj, ThreadMemPolicy, ThreadStack, Tid, Token,
        UdmabufLimits, UdmabufRefusal, Uname, UnknownSignal, Unlabelled, Unmapped, VfioDeviceFlags, VfioDeviceInfo, VfioDmaFlags, VfioIrqFlags, VfioIrqInfo, Vma, WaitEnd, Watched,
    },
    processes::{ChildFd, ChildPipes, Command, CommandEnv, NoProcesses, ProcessGroup, Processes, Stdio, WorkerError, WorkerMain, WorkerRequest, WorkerStart},
    random::{NoRandom, Random, RandomStream},
    reach::{Reach, reaches_real_device},
    ring::{
        AnyThread, BufferIndex, BufferRelease, Cns, Completion, DioAlign, FixedFile, FixedSlice, Group, IdentifyPage, NvmeCmd, NvmeCompletion, NvmeNamespace, OpKind, OtherIssuer, Polled,
        PolledRefusal, RingConfig, RingId, RingIdentity, RingIssuer, RingOp, RingStats, SingleIssuer, Slot, SqPoll, SyncKind, ZcrxBuf, ZcrxConfig, ZcrxQueue,
    },
    scheduled_os::ScheduledOs,
    seams::{DevmemBuffer, DirectBuffer, XdpBuffer, ZcrxBuffer, ZeroCopyBuffer},
    shm::{PageSize, Shm, ShmRegion},
    signals::{AltStack, Disposition, MaskHow, NoSignals, SigAction, SigActionFlags, SigHandler, SignalSet, Signals},
    site::{
        At, Call, Point, Site, clock as clock_calls, env as env_calls, fs as fs_calls, loader as loader_calls, net as net_calls, os as os_calls, processes as processes_calls, random as random_calls,
        shm as shm_calls, signals as signals_calls, threads as threads_calls,
    },
    stand_in::{Never, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoShm},
    storage::{EncryptionKey, EncryptionPolicy, FileFlags, FileTime, FileTimes, KeyStatus, RenameFlags, RwFlags, StatxAttributes, SyncRangeFlags},
    tables::{Clash, Sites},
    threads::{AtomicFlag, AtomicPointer, AtomicWord, CellId, NoBarrier, NoCondvar, NoJoinHandle, NoMutex, NoThread, NoThreads, Scheduled, Scheduler, Threads, Word, scheduler, set_scheduler},
    typed_call::{CallEnd, CallFacts, Code, SystemCall, TypedCall, Verdict, asking_convention},
};
#[doc(hidden)]
pub use self::{
    library::{check as __check_library_call, check_table as __check_library_table},
    tables::Origin as __Origin,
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
/// A world's completion ring of issuer `I`: from `Os::ring_setup` ([`AnyThread`], the default),
/// `Os::ring_setup_single_issuer` ([`SingleIssuer`]) or `Os::ring_setup_polled` ([`Polled`]).
pub type RingOf<W, I = AnyThread> = <<W as World>::Os as Os>::Ring<I>;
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
/// A world's name lookup, from `Net::resolve_start`.
pub type LookupOf<W> = <<W as World>::Net as Net>::Lookup;
/// A world's UMEM, from `Net::xdp_umem`.
pub type XdpUmemOf<W> = <<W as World>::Net as Net>::XdpUmem;
/// A world's receive half of an `AF_XDP` socket, from `Net::xdp_bind`.
pub type XdpRxOf<W> = <<W as World>::Net as Net>::XdpRx;
/// A world's transmit half of an `AF_XDP` socket, from `Net::xdp_bind`.
pub type XdpTxOf<W> = <<W as World>::Net as Net>::XdpTx;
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
    type Os: Os<
            Ring<AnyThread>: Send + Sync,
            Ring<Polled>: Send + Sync,
            Fd: AsDescriptor<Self::Fs> + AsDescriptor<Self::Net> + AsDescriptor<Self::Processes>,
            Pidfd: AsPidfd<Self::Signals> + AsDescriptor<Self::Fs> + AsDescriptor<Self::Net>,
        > + Scheduled<Self::Threads>;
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

    /// Called before a library call is made ([`WorldExt::call`]); its answer decides whether it is.
    /// A world with another inside forwards all five hooks to it; one with nothing inside answers
    /// [`Verdict::Run`], and writes the others empty. The system calls are told to the parts' own
    /// kernel, not here. Mark all five `#[track_caller]`, so that `Location::caller()` names the
    /// program's line.
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict;

    /// Called after a library call that was entered and not refused, also when it panicked. It
    /// leaves `errno` as it found it.
    #[track_caller]
    fn leave_call(&self, call: &TypedCall<'_>, end: CallEnd<'_>);

    /// Called before a labelled call `call` (`fs.sync_all`) at site `site` (`quotes.save`).
    #[track_caller]
    fn enter_site(&self, site: &'static str, call: &'static str);

    /// Called after the labelled call returns, or unwinds.
    #[track_caller]
    fn leave_site(&self);

    /// Called when the program reaches point `point`, with its payload if it has one.
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>);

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
    /// it. The wake that ends it is the world's [`Os::futex_wake`], made by whichever thread
    /// ends the initialisation, and only when a thread is waiting: a cell nobody waited for
    /// tells the world no wake.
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

    /// Calls `poll` until it answers `Some`, spinning between two polls, and returns that
    /// answer: `None` once `deadline` passes on the world's clock. Like every `_by` form it
    /// takes a last look at the deadline, so `poll` is always called at least once, and what
    /// became ready as the time ran out is answered.
    ///
    /// For a condition only a call can read (a device library's "is it done" entry): a
    /// condition that is a word in memory is [`Os::spin_wait_by`] or [`Os::spin_until_by`],
    /// which a simulated world can wake exactly.
    ///
    /// It is not a call of its own, and it allocates nothing. Each pass that finds nothing is
    /// one read of the world's clock, then [`Threads::idle_hint`] and [`Threads::spin_hint`]:
    /// those three are what a simulated world sees and counts, the hints being where it runs
    /// another thread or moves its clock. `poll` is the caller's, and is a world call when the
    /// caller makes it one ([`WorldExt::call`]).
    ///
    /// ```
    /// use worldports::{Timestamp, World};
    ///
    /// /// Waits for a device's completion flag, which only its library can read.
    /// fn completed<W: World>(w: &W, deadline: Timestamp, is_done: impl Fn() -> bool) -> Option<()> {
    ///     w.spin_poll_by(deadline, || is_done().then_some(()))
    /// }
    /// ```
    fn spin_poll_by<T>(&self, deadline: Timestamp, mut poll: impl FnMut() -> Option<T>) -> Option<T> {
        let (clock, threads) = (self.clock(), self.threads());
        loop {
            if let Some(found) = poll() {
                return Some(found);
            }
            if clock.now() >= deadline {
                return poll();
            }
            threads.idle_hint();
            threads.spin_hint();
        }
    }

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

/// Starts a call through a world: a library call, or a labelled one. Every [`World`] has it, and no
/// world can replace it, so no world can skip a call a drop must make.
pub trait WorldExt: World {
    /// Returns this world seen through `site`: `w.at(sites::SAVE).sync_all(&file)` is the call
    /// `w.fs().sync_all(&file)`, labelled so a test can fault or count it. The view has only the
    /// call the site was declared for; a world that ignores labels compiles it to the call itself.
    #[inline(always)]
    fn at<C: Call>(&self, site: Site<C>) -> At<'_, Self, C> {
        At::new(self, site)
    }
    /// Starts library call `C`, on `handle`: `.run(..)` makes it.
    #[inline(always)]
    fn call<C: LibraryCall>(&self, handle: C::Handle) -> PreparedCall<'_, Self, C> {
        PreparedCall::new(self, None, handle)
    }
}
impl<W: World> WorldExt for W {}
