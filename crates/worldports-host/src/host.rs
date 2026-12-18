//! `Host`, the production world: zero-sized, its parts thin calls over `std`.

use core::{
    any::{self, Any},
    fmt, hash,
};

use std::net::SocketAddr;

use worldports::{CallEnd, Cells, DeviceFloor, KernelTooOld, Port, Scheduled, Table, Timestamp, TypedCall, Verdict, World, WorldCell};

use crate::{
    DeviceLinux, DlLoader, Kernel, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, LibcThreads, Linux, Live, PosixShm, ProcessClock, StartupError, StdEnv, StdFs, SystemClock, ToldClock,
    kernel,
};

/// The production world: the real clock, files and environment. Zero-sized.
///
/// Most of its calls are the `std` call itself, inlined: `read`, `read_to_string`, `write`,
/// `create_dir_all`, `remove_file`, `rename`, `var_os`, `vars`, `temp_dir`, `now` and
/// `sleep_by`. For those, a program generic over `W: World` compiles on `Host` to the code it
/// would have been without the parameter: `w.fs().read(p)` is `std::fs::read(p)`. These differ:
///
/// - `read_dir` reads the whole listing into a `Vec` up front, asks each entry for its type, and
///   fails on the first entry it cannot read;
/// - `metadata` returns worldports' [`Metadata`](worldports::Metadata), not `std::fs::Metadata`;
/// - `env().var` returns `None` for a value that is not UTF-8;
/// - `threads()` locks never poison, and every wait of theirs has a deadline;
/// - [`SystemClock`]'s async `sleep_by_async` is served by a timer thread of worldports' own;
/// - in debug builds, every part's accessor but `clock()` and `env()` checks the kernel (below).
///
/// Its value is the constant of the same name, so `QuoteReader::in_world(Host)` reads as it
/// should.
///
/// **Its parameters.** `C` is its clock, a [`ProcessClock`]: [`SystemClock`] by default; it
/// keeps a copy of the process's one instance, read when the world is made, for its system calls'
/// deadlines. `K` is the [`Kernel`] its system calls and shared memory are made on: [`Linux`] by
/// default. `Host` is zero-sized over both. A world on any other process clock is
/// `Host::<C>::default()`; over another kernel, [`Host::with_kernel`], and then each labelled
/// site and point of the program is told to the kernel (its [`SiteObserver`](crate::SiteObserver) methods).
///
/// **The startup check.** [`Host::checked`] refuses, once, at startup, a kernel older than
/// Linux 7.0 and a random generator not yet seeded, with a typed [`StartupError`]; the constant
/// `Host` and `Host::default()` do not check.
/// A program that skips the check runs its calls directly, and a call that needs a newer kernel
/// fails as that kernel fails it. In debug builds, every part's accessor but `clock()` and
/// `env()` (`fs()`, `os()`, `net()`, `processes()`, `signals()`, `shm()`, `random()`,
/// `threads()`, `loader()`) also panics on an older kernel, naming the skipped check: the kernel
/// is read at the first and the answer kept, so each later check is one load. Release builds
/// carry no check on any call.
///
/// ```
/// use worldports_host::{Host, StartupError};
///
/// fn main() -> Result<(), StartupError> {
///     let host = Host::checked()?; // refuses a kernel older than Linux 7.0, or an unseeded one
///     // build the program's root in `host`: `QuoteReader::in_world(host)`
///     # let _ = host;
///     Ok(())
/// }
/// ```
///
/// A clock a test moves by hand is not a process clock: it goes through `parts!`.
///
/// ```compile_fail,E0277
/// use worldports_host::{Host, ManualClock};
///
/// let w: Host<ManualClock> = Host::default();
/// // error[E0277]: `ManualClock` is not a process clock: compose it with `parts! { clock: .. }`
/// ```
pub struct Host<C: ProcessClock = SystemClock, K: Kernel = Linux> {
    os: LibcOs<C, K>,
}

/// The production world on the system clock, as a value: `QuoteReader::in_world(Host)`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `in_world(Host)`")]
pub const Host: Host = Host {
    os: LibcOs::with_kernel(SystemClock, Linux),
};

const _: () = assert!(size_of::<Host>() == 0, "`Host` is zero-sized");

impl Host {
    /// Returns the production world after checking, once per process, that the kernel is
    /// Linux 7.0 or later and that its random generator is seeded.
    ///
    /// # Errors
    ///
    /// [`StartupError::KernelTooOld`] when the running kernel is older than Linux 7.0, or names
    /// no version; [`StartupError::RandomUnseeded`] when `getrandom(GRND_NONBLOCK)` answers
    /// `EAGAIN`.
    pub fn checked() -> Result<Self, StartupError> {
        kernel::running_kernel()?;
        kernel::seeded_on(&Linux)?;
        Ok(Host)
    }
}

impl Host<SystemClock, DeviceLinux> {
    /// Returns the world on a device's own processor after checking, once, that the running
    /// kernel is `floor` or later. Each call that needs a newer kernel than the floor answers
    /// `Unsupported` carrying [`BelowFloor`](worldports::BelowFloor), or takes its stated fallback.
    ///
    /// ```no_run
    /// use worldports::DeviceFloor;
    /// use worldports_host::Host;
    ///
    /// let w = Host::checked_on(DeviceFloor::BLUEFIELD)?;
    /// # let _ = w;
    /// # Ok::<(), worldports::KernelTooOld>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`], naming the floor, when the running kernel is older or names no version.
    #[track_caller]
    pub fn checked_on(floor: DeviceFloor) -> Result<Self, KernelTooOld> {
        let kernel = DeviceLinux::on(floor);
        kernel::check_of(&kernel)?;
        Ok(Self::over(kernel))
    }
}

impl<K: Kernel> Host<SystemClock, K> {
    /// Returns the world over `kernel`: `Host`'s typed system calls and shared memory, each made
    /// through `kernel`, which is also told the program's labelled sites. It does not check the
    /// kernel's version. On another process clock, the world over a kernel with a default is
    /// `Host::<C, K>::default()`.
    #[inline]
    #[must_use]
    pub fn with_kernel(kernel: K) -> Self {
        Self::over(kernel)
    }

    /// Returns the world over `kernel` after checking that the kernel it answers for (its
    /// `uname`) is Linux 7.0 or later and its random generator seeded: [`Host::checked`] over
    /// another kernel. Over [`Linux`] the checks are the process's, cached; over any other kernel
    /// they ask `kernel` each time.
    ///
    /// # Errors
    ///
    /// As [`Host::checked`].
    #[track_caller]
    pub fn checked_with(kernel: K) -> Result<Self, StartupError> {
        kernel::check_of(&kernel)?;
        kernel::seeded_on(&kernel)?;
        Ok(Self::over(kernel))
    }
}

impl<C: ProcessClock, K: Kernel> Host<C, K> {
    /// The world on clock `C` over `kernel`.
    #[inline]
    fn over(kernel: K) -> Self {
        Self {
            os: LibcOs::with_kernel(C::process().clone(), kernel),
        }
    }

    /// Returns the kernel the world's system calls are made on.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        self.os.kernel()
    }
}

impl<C: ProcessClock, K: Kernel + Default> Default for Host<C, K> {
    /// Returns the production world on clock `C` over `K`'s default, without the kernel check.
    #[inline]
    fn default() -> Self {
        Self::over(K::default())
    }
}

impl<C: ProcessClock, K: Kernel> Clone for Host<C, K> {
    #[inline]
    fn clone(&self) -> Self {
        Self { os: self.os.clone() }
    }
}

impl<C: ProcessClock + Copy, K: Kernel + Copy> Copy for Host<C, K> {}

// Every value of one `Host<C>` over Linux is the same value: the clock is the process's, and
// `Linux` is zero-sized.
impl<C: ProcessClock> PartialEq for Host<C> {
    #[inline]
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<C: ProcessClock> Eq for Host<C> {}

impl<C: ProcessClock> hash::Hash for Host<C> {
    #[inline]
    fn hash<H: hash::Hasher>(&self, _: &mut H) {}
}

impl<C: ProcessClock, K: Kernel> fmt::Debug for Host<C, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let clock = without_paths(any::type_name::<C>());
        if any::TypeId::of::<K>() == any::TypeId::of::<Linux>() {
            write!(f, "Host<{clock}>")
        } else {
            write!(f, "Host<{clock}, {}>", without_paths(any::type_name::<K>()))
        }
    }
}

/// Returns a type's name with every path dropped: `a::Foo<b::Bar>` is `Foo<Bar>`.
pub(crate) fn without_paths(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut segment = 0;
    for (i, c) in name.char_indices() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            if name[i..].starts_with("::") {
                out.truncate(segment);
            }
        } else {
            segment = out.len() + c.len_utf8();
        }
        if c != ':' {
            out.push(c);
        }
    }
    out
}

impl<C: ProcessClock + Scheduled<LibcThreads<C, K>>, K: Kernel> World for Host<C, K> {
    type Clock = ToldClock<C, K>;
    type Fs = StdFs<K>;
    type Env = StdEnv<K>;
    type Os = LibcOs<C, K>;
    type Net = LibcNet<C, K>;
    type Processes = LibcProcesses<C, K>;
    type Signals = LibcSignals<C, K>;
    type Shm = PosixShm<K>;
    type Loader = DlLoader<K>;
    type Random = LibcRandom<K>;
    type Threads = LibcThreads<C, K>;
    type Endpoint<P: Port> = Live<P::Live<Self>>;
    type Store<T: Table> = Live<T::Live<Self>>;

    #[inline(always)]
    fn clock(&self) -> ToldClock<C, K> {
        ToldClock::new(C::process().clone(), self.os.kernel().clone())
    }

    #[inline]
    #[track_caller]
    fn fs(&self) -> &StdFs<K> {
        kernel::backstop();
        StdFs::lend(self.os.kernel())
    }

    #[inline]
    fn env(&self) -> &StdEnv<K> {
        StdEnv::lend(self.os.kernel())
    }

    #[inline]
    #[track_caller]
    fn os(&self) -> &LibcOs<C, K> {
        kernel::backstop();
        &self.os
    }

    #[inline]
    #[track_caller]
    fn net(&self) -> &LibcNet<C, K> {
        kernel::backstop();
        LibcNet::lend(&self.os)
    }

    #[inline]
    #[track_caller]
    fn processes(&self) -> &LibcProcesses<C, K> {
        kernel::backstop();
        LibcProcesses::lend(&self.os)
    }

    #[inline]
    #[track_caller]
    fn signals(&self) -> &LibcSignals<C, K> {
        kernel::backstop();
        LibcSignals::lend(&self.os)
    }

    #[inline]
    #[track_caller]
    fn shm(&self) -> &PosixShm<K> {
        kernel::backstop();
        PosixShm::lend(self.os.kernel())
    }

    #[inline]
    #[track_caller]
    fn random(&self) -> &LibcRandom<K> {
        kernel::backstop();
        LibcRandom::lend(self.os.kernel())
    }

    #[inline]
    #[track_caller]
    fn threads(&self) -> &LibcThreads<C, K> {
        kernel::backstop();
        LibcThreads::lend(&self.os)
    }

    #[inline]
    #[track_caller]
    fn loader(&self) -> &DlLoader<K> {
        kernel::backstop();
        DlLoader::lend(self.os.kernel())
    }

    #[inline]
    fn endpoint<P: Port>(&self, _port: P, addr: SocketAddr) -> Self::Endpoint<P> {
        Live(P::connect(self, addr))
    }

    #[inline]
    fn store<T: Table>(&self, _table: T, url: &str) -> Self::Store<T> {
        Live(T::connect(self, url))
    }

    /// Keeps the value in the process's cells, the static itself: a done read is one load.
    #[inline]
    fn cached<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T> {
        Cells::PROCESS.cached(self, cell, init)
    }

    /// Keeps the value in the process's cells, waiting on the kernel's futex.
    #[inline]
    fn cached_by<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T> {
        Cells::PROCESS.cached_by(self, cell, deadline, init)
    }

    /// Installs the value in the process's cells.
    #[inline]
    fn install<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, value: T) -> &'static T {
        Cells::PROCESS.install(self, cell, value)
    }

    #[inline(always)]
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict {
        self.os.kernel().enter_call(call)
    }
    #[inline(always)]
    #[track_caller]
    fn leave_call(&self, call: &TypedCall<'_>, end: CallEnd<'_>) {
        self.os.kernel().leave_call(call, end)
    }

    /// Tells the kernel ([`SiteObserver::enter_site`](crate::SiteObserver::enter_site)); [`Linux`]: nothing.
    #[inline(always)]
    #[track_caller]
    fn enter_site(&self, site: &'static str, call: &'static str) {
        self.os.kernel().enter_site(site, call);
    }

    /// Tells the kernel ([`SiteObserver::leave_site`](crate::SiteObserver::leave_site)); [`Linux`]: nothing.
    #[inline(always)]
    #[track_caller]
    fn leave_site(&self) {
        self.os.kernel().leave_site();
    }

    /// Tells the kernel ([`SiteObserver::reach_point`](crate::SiteObserver::reach_point)); [`Linux`]: nothing.
    #[inline(always)]
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        self.os.kernel().reach_point(point, payload);
    }

    /// Checks the kernel: over [`Linux`] the running one, read once per process with `uname(2)`;
    /// over another, its own `uname`.
    #[inline]
    #[track_caller]
    fn check_kernel(&self) -> Result<(), KernelTooOld> {
        kernel::check_of(self.os.kernel()).map(drop)
    }
}

#[cfg(test)]
mod tests;
