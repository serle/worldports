//! The world: every door from a program to the outside, as one value `W: World`.
//!
//! The module is private: its items are reached through the crate root only.
//!
//! ```compile_fail,E0603
//! use worldports::world::World;
//! ```

mod descriptor;
mod env;
mod flags;
mod fork;
mod fs;
mod fs_io;
mod hand_back;
mod loader;
mod net;
mod os;
mod random;
mod shm;
mod site;
mod tables;
mod worker;

use core::any::Any;
use std::{mem, net::SocketAddr, sync::OnceLock};

pub(crate) use self::os::unsupported;
#[cfg(target_arch = "x86_64")]
pub use self::os::{CpuFeature, CpuFeatures, UnknownCpuFeature};
pub use self::{
    descriptor::{AsDescriptor, Descriptors},
    env::Env,
    flags::{FallocateFlags, FileHandle, FlockOp, LoadFlags, LockKind, OfdLock, StatFlags, Statx, StatxMask, UnlinkFlags, XattrFlags, makedev},
    fork::{ChildSafe, ForkGuard, Forked},
    fs::{DirEntry, FileId, FileKind, Fs, Metadata, OpenOptions, StatFs},
    fs_io::{FileReader, FileWriter},
    hand_back::{Discard, HandBackError},
    loader::{Issuer, Library, LoadFailure, LoadedObject, Loader},
    net::{CallError, Endpoint, LiveEndpoint, LiveStore, Port, Store, StoreError, Table},
    os::{
        AccessMode, Advice, Cap, CapSet, CloneVm, CpuSet, DiscardAdvice, DrvInfo, EventfdFlags, ExitStatus, Fd, FdsTruncated, GetrandomFlags, Interest, IoasMapFlags, IommuOption, IovaRanges,
        MapFlags, Mapping, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, Os, PageCategories, PageRegion, PageScan, PageScanReport, Pgid, Pid,
        PollEntry, ProcessAdvice, Prot, Pthread, Readiness, Rlimit, RlimitResource, SchedPolicy, Seals, Signal, StatusFlag, StatusFlags, ThreadMemPolicy, ThreadStack, Tid, Uname, UnixSocket,
        Unmapped, WaitEnd, Watched,
    },
    random::{Random, RandomStream},
    shm::{PageSize, Shm, ShmRegion},
    site::{At, Call, Point, Site, Sites, env as env_calls, fs as fs_calls, loader as loader_calls, os as os_calls, random as random_calls, shm as shm_calls},
    worker::{Worker, WorkerError, WorkerExit, WorkerMain, WorkerStart},
};
use crate::{Clock, KernelTooOld, Spawn};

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
/// A world's process descriptor (a pidfd), from `Os::pidfd_open`.
pub type PidfdOf<W> = <<W as World>::Os as Os>::Pidfd;
/// A world's fork guard: what a long-lived object keeps to know it is in a forked child.
pub type ForkGuardOf<W> = <<W as World>::Os as Os>::ForkGuard;
/// A world's worker type: a process started by `Os::fork_worker`.
pub type WorkerOf<W> = <<W as World>::Os as Os>::Worker;

/// Everything outside a program's own memory that it touches, as one value.
///
/// The clock, the files, the environment, the system calls, shared memory, the dynamic loader,
/// and the program's own network services and data stores.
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
/// mapped or polled by the system calls, and a descriptor the system calls make (a memfd) can be
/// made durable by the files. Code generic over `W: World` gets them without a bound of its own.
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
    label = "a world names its clock, files, environment, system calls, shared memory and loader"
)]
pub trait World: Clone + Send + Sync + 'static {
    /// The clock: reading time, sleeping, starting threads.
    type Clock: Clock + Spawn;
    /// The files: everything named by a path, open files and directories, durability, locks.
    type Fs: Fs<File: AsDescriptor<Self::Os>, Dir: AsDescriptor<Self::Os>>;
    /// The environment variables.
    type Env: Env;
    /// The system calls: kernel objects other than file contents.
    type Os: Os<Fd: AsDescriptor<Self::Fs>, Pidfd: AsDescriptor<Self::Fs>, UnixSocket: AsDescriptor<Self::Fs>>;
    /// Named shared-memory regions.
    type Shm: Shm<Region: AsDescriptor<Self::Os> + AsDescriptor<Self::Fs>>;
    /// The dynamic linker: `dlopen`, `dlsym`, the link map.
    type Loader: Loader;
    /// The randomness: `getrandom`, and the reproducible streams drawn from it.
    type Random: Random;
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

    /// Returns the shared memory.
    fn shm(&self) -> &Self::Shm;

    /// Returns the dynamic linker.
    fn loader(&self) -> &Self::Loader;

    /// Returns the randomness.
    fn random(&self) -> &Self::Random;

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

    /// Returns the value of a process-wide cache, kept per world by a world that models more
    /// than one machine in a process.
    ///
    /// A library that caches a fact of the machine in a `static OnceLock` (a resolved symbol, a
    /// boot id) reads it as `w.cached(&FACT, init)`. The default is `FACT.get_or_init(init)`. A
    /// world that models several machines in one process keeps one value per world, keyed by
    /// the static's address, so two of them never share a fact; a value once handed out stays
    /// valid for the rest of the process, and a forked child keeps it (a world whose child
    /// stands for a real `fork` answers the child with its parent's values).
    ///
    /// `init` may call this world's parts, and may call `cached` for **another** static (a
    /// library's table binding its library through the library's own cell); a world must not
    /// hold a lock of its own across `init`. As with `get_or_init`, `init` runs once per world
    /// and static, and a call for the **same** static inside its own `init` deadlocks.
    #[inline]
    fn cached<T: Send + Sync + 'static>(&self, process: &'static OnceLock<T>, init: impl FnOnce() -> T) -> &'static T {
        process.get_or_init(init)
    }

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
