//! `Parts`, a world composed from parts, and `parts!`, which fills every part not named with
//! `Host`'s.

use core::any::Any;
use std::net::SocketAddr;

use worldports::{
    AnyThread, AsDescriptor, AsPidfd, CallEnd, CellScope, Cells, Clock, Env, Fs, KernelTooOld, Loader, Net, Os, PerProcess, PerWorld, Polled, Port, Processes, Random, Scheduled, Shm, Signals, Table,
    Threads, Timestamp, TypedCall, Verdict, World, WorldCell,
};

use crate::{DlLoader, Kernel, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, LibcThreads, Linux, Live, PosixShm, StdEnv, StdFs, SystemClock, running_kernel};

/// A world composed from parts: one field per part, each named as its accessor.
///
/// Write it with [`parts!`](crate::parts), which takes only the parts a test replaces and fills
/// the rest with [`Host`](struct@crate::Host)'s:
///
/// ```
/// use worldports::prelude::*;
/// use worldports_host::{ManualClock, parts};
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let w = parts! { clock: clock.clone() }; // Host's other parts, a hand-moved clock
/// assert_eq!(w.clock().now().to_string(), "t+0s");
/// ```
///
/// The fields are public, so the full literal is the same value, its system calls reading
/// deadlines on the world's clock:
///
/// ```
/// use worldports::Cells;
/// use worldports_host::{DlLoader, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, LibcThreads, Linux, ManualClock, Parts, PosixShm, StdEnv, StdFs, parts};
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let literal = Parts { clock: clock.clone(), fs: StdFs, env: StdEnv, os: LibcOs::reading(clock.clone()), net: LibcNet::reading(clock.clone()), processes: LibcProcesses::reading(clock.clone()), signals: LibcSignals::reading(clock.clone()), shm: PosixShm, loader: DlLoader, random: LibcRandom, threads: LibcThreads::reading(clock.clone()), kernel: Linux, cells: Cells::new() };
/// let mut same = parts! { clock: clock.clone() };
/// same = literal; // one type: the literal is what `parts!` writes
/// # let _ = same;
/// ```
///
/// A full literal names every part, so it changes each time a part is added to the world;
/// `parts!` names only the parts replaced.
///
/// The defaults name a world over [`Linux`]: `Parts` is what `parts! {}` writes, and
/// `Parts<ManualClock>` what `parts! { clock: ManualClock::at(..) }` does.
///
/// Each type parameter must be the part it names, so a value that is not one is refused where
/// it is written:
///
/// ```compile_fail,E0277
/// use worldports_host::parts;
///
/// let w = parts! { env: 42 };
/// // error[E0277]: `{integer}` is not an environment part: it does not implement `Env`
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Parts<
    C: Clock = SystemClock,
    F: Fs = StdFs,
    E: Env = StdEnv,
    O: Os = LibcOs<C>,
    N: Net = LibcNet<C>,
    Ps: Processes = LibcProcesses<C, Linux, E>,
    Sg: Signals = LibcSignals<C>,
    S: Shm = PosixShm,
    L: Loader = DlLoader,
    R: Random = LibcRandom,
    Th: Threads = LibcThreads<C>,
    K: Kernel = Linux,
    Cs: CellScope = PerWorld,
> {
    /// The clock: [`World::clock`] returns a clone of it.
    pub clock: C,
    /// The files: [`World::fs`] lends it.
    pub fs: F,
    /// The environment: [`World::env`] lends it.
    pub env: E,
    /// The system calls: [`World::os`] lends it.
    pub os: O,
    /// The network: [`World::net`] lends it.
    pub net: N,
    /// The child processes: [`World::processes`] lends it.
    pub processes: Ps,
    /// The signals: [`World::signals`] lends it.
    pub signals: Sg,
    /// The shared memory: [`World::shm`] lends it.
    pub shm: S,
    /// The dynamic linker: [`World::loader`] lends it.
    pub loader: L,
    /// The randomness: [`World::random`] lends it.
    pub random: R,
    /// The threads: [`World::threads`] lends it. Every other part must be [`Scheduled`] by it.
    pub threads: Th,
    /// The world's kernel: it hears the library calls, the labelled sites and the points. Each part
    /// carries a kernel of its own: `parts!` gives the parts it fills this one.
    pub kernel: K,
    /// Where the world keeps the values a library caches with [`World::cached`]: its own
    /// ([`Cells::new`], what `parts!` writes), so a value computed through a replaced part never
    /// reaches `Host`'s; or the process's ([`Cells::PROCESS`]), shared with `Host`, which only a
    /// world on the kernel's threads may name.
    pub cells: Cells<Cs>,
}

impl Parts<SystemClock, StdFs, StdEnv, LibcOs, LibcNet, LibcProcesses, LibcSignals, PosixShm, DlLoader, LibcRandom, LibcThreads, Linux, PerProcess> {
    /// Returns [`Host`](struct@crate::Host)'s parts, each in its field, sharing `Host`'s cells:
    /// what `parts! { cells: Cells::PROCESS }` writes.
    #[inline]
    #[must_use]
    pub const fn host() -> Self {
        Self {
            clock: SystemClock,
            fs: StdFs,
            env: StdEnv,
            os: LibcOs::reading(SystemClock),
            net: LibcNet::reading(SystemClock),
            processes: LibcProcesses::reading(SystemClock),
            signals: LibcSignals::reading(SystemClock),
            shm: PosixShm,
            loader: DlLoader,
            random: LibcRandom,
            threads: LibcThreads::reading(SystemClock),
            kernel: Linux,
            cells: Cells::PROCESS,
        }
    }
}

impl<C: Clock, F: Fs, E: Env, O: Os, N: Net, Ps: Processes, Sg: Signals, S: Shm, L: Loader, R: Random, Th: Threads, K: Kernel, Cs: CellScope> Parts<C, F, E, O, N, Ps, Sg, S, L, R, Th, K, Cs> {
    /// Returns this world with `cells` in place of its own: `parts.with_cells(Cells::PROCESS)`
    /// for a `Parts` named by type (a struct update cannot change a type parameter).
    #[inline]
    #[must_use]
    #[expect(clippy::type_complexity, reason = "the same `Parts`, its last parameter changed")]
    pub fn with_cells<Cs2: CellScope>(self, cells: Cells<Cs2>) -> Parts<C, F, E, O, N, Ps, Sg, S, L, R, Th, K, Cs2> {
        let Self {
            clock,
            fs,
            env,
            os,
            net,
            processes,
            signals,
            shm,
            loader,
            random,
            threads,
            kernel,
            cells: _,
        } = self;
        Parts {
            clock,
            fs,
            env,
            os,
            net,
            processes,
            signals,
            shm,
            loader,
            random,
            threads,
            kernel,
            cells,
        }
    }
}

impl<C: Clock, C2: Clock, K2: Kernel, F: Fs, E: Env + 'static, O: Os, N: Net, Sg: Signals, S: Shm, L: Loader, R: Random, Th: Threads, K: Kernel, Cs: CellScope>
    Parts<C, F, E, O, N, LibcProcesses<C2, K2>, Sg, S, L, R, Th, K, Cs>
{
    /// Returns this world with its processes part starting children from the world's
    /// environment: what `parts!` does to the processes part it fills.
    #[doc(hidden)]
    #[inline]
    #[must_use]
    #[expect(clippy::type_complexity, reason = "the same `Parts`, its processes part's environment changed")]
    pub fn __children_from_env(self) -> Parts<C, F, E, O, N, LibcProcesses<C2, K2, E>, Sg, S, L, R, Th, K, Cs> {
        let Self {
            clock,
            fs,
            env,
            os,
            net,
            processes,
            signals,
            shm,
            loader,
            random,
            threads,
            kernel,
            cells,
        } = self;
        Parts {
            processes: processes.with_env(env.clone()),
            clock,
            fs,
            env,
            os,
            net,
            signals,
            shm,
            loader,
            random,
            threads,
            kernel,
            cells,
        }
    }
}

impl<C, F, E, O, N, Ps, Sg, S, L, R, Th, K, Cs> World for Parts<C, F, E, O, N, Ps, Sg, S, L, R, Th, K, Cs>
where
    C: Clock + Scheduled<Th>,
    F: Fs<File: AsDescriptor<O> + AsDescriptor<N> + AsDescriptor<Ps>, Dir: AsDescriptor<O>> + Scheduled<Th> + 'static,
    E: Env + Scheduled<Th> + 'static,
    O: Os<Ring<AnyThread>: Send + Sync, Ring<Polled>: Send + Sync, Fd: AsDescriptor<F> + AsDescriptor<N> + AsDescriptor<Ps>, Pidfd: AsPidfd<Sg> + AsDescriptor<F> + AsDescriptor<N>>
        + Scheduled<Th>
        + 'static,
    N: Net<
            TcpStream: AsDescriptor<O> + AsDescriptor<Ps>,
            TcpListener: AsDescriptor<O> + AsDescriptor<Ps>,
            UdpSocket: AsDescriptor<O> + AsDescriptor<Ps>,
            UnixStream: AsDescriptor<O> + AsDescriptor<Ps>,
            UnixStreamListener: AsDescriptor<O> + AsDescriptor<Ps>,
            UnixSeqpacket: AsDescriptor<O> + AsDescriptor<Ps> + AsDescriptor<F>,
            UnixSeqpacketListener: AsDescriptor<O> + AsDescriptor<Ps>,
            ReceivedFd: AsDescriptor<O> + AsDescriptor<F>,
            ReceivedSocket: AsDescriptor<O> + AsDescriptor<Ps>,
        > + Scheduled<Th>,
    Ps: Processes<
            Child: AsDescriptor<O> + AsPidfd<Sg> + AsDescriptor<N>,
            PipeReader: AsDescriptor<O> + AsDescriptor<N>,
            PipeWriter: AsDescriptor<O> + AsDescriptor<N>,
            InheritedFd: AsDescriptor<O> + AsDescriptor<N> + AsDescriptor<F>,
        > + Scheduled<Th>
        + 'static,
    Sg: Signals<Subscription: AsDescriptor<O>> + Scheduled<Th> + 'static,
    S: Shm<Region: AsDescriptor<O> + AsDescriptor<F> + AsDescriptor<N> + AsDescriptor<Ps>> + Scheduled<Th> + 'static,
    L: Loader + Scheduled<Th> + 'static,
    R: Random + Scheduled<Th>,
    Th: Threads + Scheduled<Th>,
    K: Kernel,
    Cs: CellScope,
    Cells<Cs>: Scheduled<Th>,
{
    type Clock = C;
    type Fs = F;
    type Env = E;
    type Os = O;
    type Net = N;
    type Processes = Ps;
    type Signals = Sg;
    type Shm = S;
    type Loader = L;
    type Random = R;
    type Threads = Th;
    type Endpoint<P: Port> = Live<P::Live<Self>>;
    type Store<T: Table> = Live<T::Live<Self>>;

    #[inline]
    fn clock(&self) -> C {
        self.clock.clone()
    }

    #[inline]
    fn fs(&self) -> &F {
        &self.fs
    }

    #[inline]
    fn env(&self) -> &E {
        &self.env
    }

    #[inline]
    fn os(&self) -> &O {
        &self.os
    }

    #[inline]
    fn net(&self) -> &N {
        &self.net
    }

    #[inline]
    fn processes(&self) -> &Ps {
        &self.processes
    }

    #[inline]
    fn signals(&self) -> &Sg {
        &self.signals
    }

    #[inline]
    fn shm(&self) -> &S {
        &self.shm
    }

    #[inline]
    fn loader(&self) -> &L {
        &self.loader
    }

    #[inline]
    fn random(&self) -> &R {
        &self.random
    }

    #[inline]
    fn threads(&self) -> &Th {
        &self.threads
    }

    #[inline]
    fn endpoint<P: Port>(&self, _port: P, addr: SocketAddr) -> Self::Endpoint<P> {
        Live(P::connect(self, addr))
    }

    #[inline]
    fn store<T: Table>(&self, _table: T, url: &str) -> Self::Store<T> {
        Live(T::connect(self, url))
    }

    #[inline(always)]
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict {
        self.kernel.enter_call(call)
    }
    #[inline(always)]
    #[track_caller]
    fn leave_call(&self, call: &TypedCall<'_>, end: CallEnd<'_>) {
        self.kernel.leave_call(call, end)
    }

    /// Tells the world's kernel.
    #[inline(always)]
    #[track_caller]
    fn enter_site(&self, site: &'static str, call: &'static str) {
        self.kernel.enter_site(site, call);
    }

    /// Tells the world's kernel.
    #[inline(always)]
    #[track_caller]
    fn leave_site(&self) {
        self.kernel.leave_site();
    }

    /// Tells the world's kernel.
    #[inline(always)]
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        self.kernel.reach_point(point, payload);
    }

    /// Keeps the value in the world's [`Cells`]: its own unless it was given the process's.
    #[inline]
    fn cached<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T> {
        self.cells.cached(self, cell, init)
    }

    /// Keeps the value in the world's [`Cells`], waiting on its `os` futex.
    #[inline]
    fn cached_by<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T> {
        self.cells.cached_by(self, cell, deadline, init)
    }

    /// Installs the value in the world's [`Cells`].
    #[inline]
    fn install<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, value: T) -> &'static T {
        self.cells.install(self, cell, value)
    }

    /// Checks the running kernel, as `Host` does: the parts that pass a call to the real system
    /// need Linux 7.0 or later. It checks the machine, whatever kernel `os` is built on (a
    /// modelled `uname` included); [`Host::checked_with`](crate::Host::checked_with) checks a
    /// kernel.
    #[inline]
    fn check_kernel(&self) -> Result<(), KernelTooOld> {
        running_kernel().map(drop)
    }
}

/// Composes a world from the parts named, filling every other part with [`Host`](struct@crate::Host)'s.
///
/// The block is `key: value` pairs, separated by commas, each key at most once, in any order.
/// The keys are the parts' accessors:
///
/// | Key | Value | When left out |
/// |---|---|---|
/// | `clock` | a [`Clock`]: its calls are told to the `kernel:`, if one is given ([`ToldClock`](crate::ToldClock)) | [`SystemClock`], told in the same way |
/// | `fs` | an [`Fs`] | [`StdFs`](struct@StdFs) |
/// | `env` | an [`Env`] | [`StdEnv`](struct@StdEnv) |
/// | `os` | an [`Os`] | [`LibcOs`] reading the world's clock |
/// | `net` | a [`Net`] | [`LibcNet`](struct@LibcNet) reading the world's clock |
/// | `processes` | a [`Processes`] | [`LibcProcesses`](struct@LibcProcesses) reading the world's clock, its children starting from the world's environment |
/// | `signals` | a [`Signals`] | [`LibcSignals`](struct@LibcSignals) reading the world's clock |
/// | `shm` | a [`Shm`] | [`PosixShm`](struct@PosixShm) |
/// | `loader` | a [`Loader`] | [`DlLoader`](struct@DlLoader) |
/// | `random` | a [`Random`] | [`LibcRandom`](struct@LibcRandom) |
/// | `threads` | a [`Threads`], which schedules every other part | [`LibcThreads`](struct@LibcThreads) reading the world's clock |
/// | `kernel` | a [`Kernel`](crate::Kernel): it fills every part not given, and hears the sites and the library calls | [`Linux`] |
/// | `cells` | a [`Cells`], where [`World::cached`] keeps its values: `Cells::PROCESS` shares the process's | [`Cells::new()`]: the world's own |
///
/// The kernel is the whole world's: every part left out is made over it. A part given by hand
/// carries a kernel of its own, or none, and is told to that one. The clock is the exception: it
/// cannot carry one, so this kernel is told of whichever clock the world has.
///
/// ```
/// use worldports::prelude::*;
/// use worldports::DeviceFloor;
/// use worldports_host::{DeviceLinux, ManualClock, parts};
///
/// let w = parts! { kernel: DeviceLinux::on(DeviceFloor::BLUEFIELD), clock: ManualClock::at("2026-12-09T14:30:00Z") };
/// assert!(w.os().getpid().as_raw() > 0);
/// ```
///
/// It writes the [`Parts`] literal with every field filled, the clock evaluated first; the system
/// calls, network and threads left to `Host` read their deadlines on that clock
/// (`LibcOs::reading(clock.clone())`), and the processes part left to `Host` starts its children
/// from a clone of the environment the world was given (`.with_env(env.clone())`), or from the
/// process's own when `env` is left to `Host` too.
/// `parts! {}` is [`Parts::host()`] with [`Cells`] of its own. The cost is that of the literal: a
/// field read per accessor.
///
/// ```
/// use std::{ffi::OsString, time::Duration};
///
/// use worldports::{Scheduled, prelude::*};
/// use worldports_host::{ManualClock, parts};
///
/// /// The test's environment: one variable.
/// #[derive(Clone)]
/// struct FeedDir(String);
///
/// /// Its reads never block, so any `Threads` schedules it.
/// impl<T: Threads> Scheduled<T> for FeedDir {}
///
/// impl Env for FeedDir {
///     fn args_os(&self) -> Vec<OsString> {
///         Vec::new()
///     }
///     fn var_os(&self, key: &str) -> Option<OsString> {
///         (key == "SPX_FEED_DIR").then(|| self.0.clone().into())
///     }
///     fn vars(&self) -> Vec<(OsString, OsString)> {
///         vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
///     }
/// }
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let w = parts! { clock: clock.clone(), env: FeedDir("/srv/feeds".into()) };
///
/// clock.advance(Duration::from_secs(90));
/// assert_eq!(w.clock().now().to_string(), "t+90s");
/// assert_eq!(w.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
/// ```
///
/// An unknown key or a repeated one is refused, naming it; the error points at the whole
/// invocation:
///
/// ```compile_fail
/// use worldports_host::{ManualClock, parts};
///
/// let w = parts! { clokc: ManualClock::at("2026-12-09T14:30:00Z") };
/// // error: no key `clokc` in parts!; the keys are clock, fs, env, os, net, processes, signals, shm, loader, random, threads, kernel, cells
/// ```
///
/// ```compile_fail
/// use worldports_host::{StdEnv, parts};
///
/// let w = parts! { env: StdEnv, env: StdEnv };
/// // error: the key `env` is given twice in parts!
/// ```
#[macro_export]
macro_rules! parts {
    // Done: every slot that is still empty takes `Host`'s part, over the world's kernel.
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ;) => {{
        let untold = $crate::parts!(@or [$($clock)?] $crate::SystemClock);
        let kernel = $crate::parts!(@or [$($kernel)?] $crate::Linux);
        let os = $crate::parts!(@or [$($os)?] $crate::LibcOs::with_kernel(::core::clone::Clone::clone(&untold), ::core::clone::Clone::clone(&kernel)));
        let net = $crate::parts!(@or [$($net)?] $crate::LibcNet::with_kernel(::core::clone::Clone::clone(&untold), ::core::clone::Clone::clone(&kernel)));
        let processes = $crate::parts!(@or [$($processes)?] $crate::LibcProcesses::with_kernel(::core::clone::Clone::clone(&untold), ::core::clone::Clone::clone(&kernel)));
        let signals = $crate::parts!(@or [$($signals)?] $crate::LibcSignals::with_kernel(::core::clone::Clone::clone(&untold), ::core::clone::Clone::clone(&kernel)));
        let threads = $crate::parts!(@or [$($threads)?] $crate::LibcThreads::with_kernel(::core::clone::Clone::clone(&untold), ::core::clone::Clone::clone(&kernel)));
        let parts = $crate::Parts {
            clock: $crate::parts!(@clock [$($clock)?] [$($kernel)?] untold kernel),
            fs: $crate::parts!(@or [$($fs)?] $crate::StdFs::with_kernel(::core::clone::Clone::clone(&kernel))),
            env: $crate::parts!(@or [$($env)?] $crate::StdEnv::with_kernel(::core::clone::Clone::clone(&kernel))),
            os,
            net,
            processes,
            signals,
            shm: $crate::parts!(@or [$($shm)?] $crate::PosixShm::with_kernel(::core::clone::Clone::clone(&kernel))),
            loader: $crate::parts!(@or [$($loader)?] $crate::DlLoader::with_kernel(::core::clone::Clone::clone(&kernel))),
            random: $crate::parts!(@or [$($random)?] $crate::LibcRandom::with_kernel(::core::clone::Clone::clone(&kernel))),
            threads,
            kernel,
            cells: $crate::parts!(@or [$($cells)?] $crate::__worldports::Cells::new()),
        };
        $crate::parts!(@children [$($processes)?] [$($env)?] parts)
    }};

    (@slots [] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; clock : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$value] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; fs : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$value] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; env : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$value] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; os : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$value] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; net : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$value] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; processes : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$value] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; signals : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$value] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; shm : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$value] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; loader : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$value] [$($random)?] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; random : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$value] [$($threads)?] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [] [$($kernel:expr)?] [$($cells:expr)?] ; threads : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$value] [$($kernel)?] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [] [$($cells:expr)?] ; kernel : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$value] [$($cells)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [] ; cells : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$($env)?] [$($os)?] [$($net)?] [$($processes)?] [$($signals)?] [$($shm)?] [$($loader)?] [$($random)?] [$($threads)?] [$($kernel)?] [$value] ; $($($rest)*)?)
    };

    // A known key whose slot is already filled.
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] [$($os:expr)?] [$($net:expr)?] [$($processes:expr)?] [$($signals:expr)?] [$($shm:expr)?] [$($loader:expr)?] [$($random:expr)?] [$($threads:expr)?] [$($kernel:expr)?] [$($cells:expr)?] ; $key:ident : $($rest:tt)*) => {
        $crate::parts!(@unknown_or_repeated $key)
    };
    (@slots $($rest:tt)*) => {
        ::core::compile_error!("parts! takes `key: value` pairs separated by commas; the keys are clock, fs, env, os, net, processes, signals, shm, loader, random, threads, kernel, cells")
    };

    (@unknown_or_repeated clock) => { ::core::compile_error!("the key `clock` is given twice in parts!") };
    (@unknown_or_repeated fs) => { ::core::compile_error!("the key `fs` is given twice in parts!") };
    (@unknown_or_repeated env) => { ::core::compile_error!("the key `env` is given twice in parts!") };
    (@unknown_or_repeated os) => { ::core::compile_error!("the key `os` is given twice in parts!") };
    (@unknown_or_repeated net) => { ::core::compile_error!("the key `net` is given twice in parts!") };
    (@unknown_or_repeated processes) => { ::core::compile_error!("the key `processes` is given twice in parts!") };
    (@unknown_or_repeated signals) => { ::core::compile_error!("the key `signals` is given twice in parts!") };
    (@unknown_or_repeated shm) => { ::core::compile_error!("the key `shm` is given twice in parts!") };
    (@unknown_or_repeated loader) => { ::core::compile_error!("the key `loader` is given twice in parts!") };
    (@unknown_or_repeated random) => { ::core::compile_error!("the key `random` is given twice in parts!") };
    (@unknown_or_repeated threads) => { ::core::compile_error!("the key `threads` is given twice in parts!") };
    (@unknown_or_repeated kernel) => { ::core::compile_error!("the world's kernel is given twice: `kernel` appears once in parts!, and not in observed!, whose kernel is the observer's") };
    (@unknown_or_repeated cells) => { ::core::compile_error!("the key `cells` is given twice in parts!") };
    (@unknown_or_repeated sites) => { $crate::parts!(@observed sites) };
    (@unknown_or_repeated observer) => { $crate::parts!(@observed observer) };
    (@observed $key:ident) => {
        ::core::compile_error!(::core::concat!("no key `", ::core::stringify!($key), "` in parts!: a test that watches its world writes `observed! { observer: .. }`, and a production kernel is `kernel:`"))
    };
    (@unknown_or_repeated $key:ident) => {
        ::core::compile_error!(::core::concat!("no key `", ::core::stringify!($key), "` in parts!; the keys are clock, fs, env, os, net, processes, signals, shm, loader, random, threads, kernel, cells"))
    };

    (@or [$value:expr] $default:expr) => { $value };
    (@or [] $default:expr) => { $default };

    // The world's clock: told to the world's kernel, whichever clock it is. With no kernel given
    // there is nobody to tell, and the clock is handed out as it is.
    (@clock [$($value:expr)?] [] $clock:ident $kernel:ident) => { $clock };
    (@clock [$($value:expr)?] [$k:expr] $clock:ident $kernel:ident) => { $crate::ToldClock::new($clock, ::core::clone::Clone::clone(&$kernel)) };

    // The processes part left to `Host` starts its children from the environment the world was
    // given. Left to `Host` as well, it reads the process's own, and a child's start tells nobody
    // of that read.
    (@children [$processes:expr] [$($env:expr)?] $parts:ident) => { $parts };
    (@children [] [] $parts:ident) => { $parts };
    (@children [] [$env:expr] $parts:ident) => { $parts.__children_from_env() };

    ($($body:tt)*) => { $crate::parts!(@slots [] [] [] [] [] [] [] [] [] [] [] [] [] ; $($body)*) };
}

/// A test's world: [`parts!`] with one [`Observer`](crate::Observer) told everything.
///
/// `observer:` comes first; the other keys are those of `parts!`, without `kernel:`.
/// Only with the feature `test_util`, so a production build cannot name it.
///
/// ```
/// use worldports::{Verdict, prelude::*};
/// use worldports_host::{Observer, TypedCall, observed};
///
/// /// Refuses to open another descriptor.
/// #[derive(Clone)]
/// struct NoMoreFiles;
/// impl Observer for NoMoreFiles {
///     fn enter(&self, call: &TypedCall<'_>) -> Verdict {
///         if call.entry() == "os.eventfd" { call.refusal("EMFILE") } else { Verdict::Run }
///     }
/// }
///
/// let w = observed! { observer: NoMoreFiles };
/// assert_eq!(w.os().eventfd(0, worldports::EventfdFlags::empty()).unwrap_err().raw_os_error(), Some(24));
/// ```
#[cfg(feature = "test_util")]
#[macro_export]
macro_rules! observed {
    (observer: $observer:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [] [] [] [] [] [] [] [] [] [] [] [$crate::Observed::new($observer)] [] ; $($($rest)*)?)
    };
    ($($rest:tt)*) => {
        ::core::compile_error!("observed! takes `observer: ..` first, then the keys of parts!")
    };
}
