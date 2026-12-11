//! What a [`Kernel`](super::Kernel) is told besides the calls: the typed call being made
//! (`TypedCall`), a resource kept for good (`Leaked`), and the program's labelled sites
//! (`SiteObserver`).

use core::{any::Any, fmt, num::NonZeroUsize, ptr::NonNull};
use std::{io, os::fd::BorrowedFd};
use worldports::{Pid, Signal};

/// The typed call a part is making, as [`Kernel::enter`](super::Kernel::enter) and
/// [`Kernel::leave`](super::Kernel::leave) see it: its catalogue entry and a description of its
/// arguments, written only when asked for.
///
/// The entry is the contract's (`<os_calls::Munmap as Call>::ENTRY`, `os.munmap`), so a fault
/// declared on a site's call and a fault declared on the kernel's name the same thing.
#[derive(Clone, Copy)]
pub struct TypedCall<'a> {
    entry: &'static str,
    detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result,
}

impl<'a> TypedCall<'a> {
    /// Returns the call `entry` whose arguments `detail` writes.
    #[inline(always)]
    #[must_use]
    pub const fn new(entry: &'static str, detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result) -> Self {
        Self { entry, detail }
    }
    /// Returns the call's catalogue entry (`os.munmap`).
    #[inline(always)]
    #[must_use]
    pub const fn entry(&self) -> &'static str {
        self.entry
    }
}

/// Writes the call's arguments (`0x7f…+0x2000 0..4096`), the work done only now.
impl fmt::Display for TypedCall<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (self.detail)(f)
    }
}

impl fmt::Debug for TypedCall<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {self}", self.entry)
    }
}

/// A resource made over a [`Kernel`](super::Kernel) that its owner keeps for the rest of the
/// process (`Leak::leak`), as [`Kernel::leak`](super::Kernel::leak) is told of it.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Leaked<'a> {
    /// A mapped run (`LibcMapping`).
    Mapping {
        /// The run's address.
        addr: NonNull<u8>,
        /// Its length.
        len: NonZeroUsize,
    },
    /// A mapped run whose drop could not unmap it (`LibcMapping`): a run `mseal` sealed, whose
    /// `munmap` answers `EPERM`, or one whose `munmap` the kernel refused. It stays mapped for
    /// the rest of the process. Told of a drop rather than a `leak`, so a world reports it.
    Unmappable {
        /// The run's address.
        addr: NonNull<u8>,
        /// Its length.
        len: NonZeroUsize,
        /// The `munmap`'s answer.
        error: &'a io::Error,
    },
    /// A descriptor (`LibcFd`).
    Fd(BorrowedFd<'a>),
    /// A socket (`LibcTcpStream`, `LibcUnixSeqpacket`, and the other sockets of `LibcNet`).
    Socket(BorrowedFd<'a>),
    /// A shared-memory region and its descriptor (`PosixRegion`).
    Region {
        /// The region's address.
        addr: NonNull<u8>,
        /// Its length.
        len: usize,
        /// Its descriptor.
        fd: BorrowedFd<'a>,
    },
    /// A child process (`LibcChild`): kept by `leak`, or left running by a drop that could not
    /// confirm its end within its bound. Nobody reaps it.
    Child {
        /// The number it had at its start.
        pid: Pid,
        /// Its pidfd, still open.
        pidfd: BorrowedFd<'a>,
    },
    /// A subscription to a signal (`LibcSubscription`): its slot stays claimed.
    Subscription {
        /// The signal it is subscribed to.
        signal: Signal,
        /// Its slot's eventfd, which the table never closes.
        eventfd: BorrowedFd<'a>,
    },
    /// A completion ring (`LibcRing`): kept by `leak`, or by a drop whose wait for the kernel
    /// passed its bound. Its descriptor stays open, its mappings mapped, its registrations in
    /// the kernel's tables.
    Ring {
        /// The ring's descriptor.
        fd: BorrowedFd<'a>,
        /// The operations still in flight.
        in_flight: u32,
    },
    /// A thread whose handle (`LibcJoinHandle`) was kept: the thread runs on, detached.
    Thread {
        /// The thread's name.
        name: &'a str,
    },
    /// A thread whose handle was dropped unjoined while it still ran: it runs on, detached. Told
    /// of a drop rather than a `leak`, so a world reports it.
    Detached {
        /// The thread's name.
        name: &'a str,
    },
}

/// What a world is told of the program's labelled sites and points.
///
/// It is the `sites` slot of [`Parts`](crate::Parts), to which its `World::enter_site`,
/// `leave_site` and `reach_point` forward. Every method defaults to nothing, as `()` does.
///
/// Every [`Kernel`](super::Kernel) is one, so a test that fault-injects a kernel-backed part
/// names the same kernel as the observer, and a fault declared on a site reaches it once:
/// `parts! { clock: c.clone(), os: LibcOs::with_kernel(c, k.clone()), sites: k }`.
pub trait SiteObserver: Clone + Send + Sync + 'static {
    /// Called before a labelled call `call` (`fs.sync_all`) at site `site` (`quotes.save`).
    #[inline(always)]
    #[track_caller]
    fn enter_site(&self, site: &'static str, call: &'static str) {
        let _ = (site, call);
    }
    /// Called after the labelled call returns, or unwinds.
    #[inline(always)]
    #[track_caller]
    fn leave_site(&self) {}
    /// Called when the program reaches point `point`, with its payload if it has one.
    #[inline(always)]
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        let _ = (point, payload);
    }
}

/// No observer: every site and point passes unseen.
impl SiteObserver for () {}
