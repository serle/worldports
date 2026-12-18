//! What a [`Kernel`](super::Kernel) is told besides the calls: the typed call being made
//! (`TypedCall`), a resource kept for good (`Leaked`), and the program's labelled sites
//! (`SiteObserver`).

use core::{any::Any, fmt, num::NonZeroUsize, ptr::NonNull};
use std::{io, os::fd::BorrowedFd};
use worldports::{CallEnd, Pid, Signal, Verdict};

pub use worldports::TypedCall;

/// A resource made over a [`Kernel`](super::Kernel) that its owner keeps for the rest of the
/// process (`Leak::leak`), or one its owner reports (`Os::report_leak`), as
/// [`Kernel::leak`](super::Kernel::leak) is told of it.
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
    /// A descriptor (`LibcFd`), or the memory file of a library set, which `DlLoader` keeps open
    /// once the set is loaded.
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
    /// A resource the world did not make, which its owner reported by `Os::report_leak`.
    Reported {
        /// The resource's type.
        what: &'a str,
        /// Which one it was, and what stopped its release.
        why: fmt::Arguments<'a>,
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
/// Every [`Kernel`](super::Kernel) is one: the world's kernel hears the sites, the points and the
/// library calls (`parts! { kernel: k }`). Every method defaults to nothing. A kernel that wraps
/// another forwards all five.
pub trait SiteObserver: Clone + Send + Sync + 'static {
    /// Called before a library call is made. Its answer decides whether it is. Keeps `errno`.
    #[inline(always)]
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict {
        let _ = call;
        Verdict::Run
    }
    /// Called after a library call that was entered and not refused. Keeps `errno`; ask
    /// `end.failure()` first.
    #[inline(always)]
    #[track_caller]
    fn leave_call(&self, call: &TypedCall<'_>, end: CallEnd<'_>) {
        let _ = (call, end);
    }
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
