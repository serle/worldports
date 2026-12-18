//! `HostDescriptor`: what `Host`'s parts read from a resource named in a call, a borrowed
//! descriptor or none.

use core::{
    fmt,
    sync::atomic::{AtomicU8, Ordering::Relaxed},
};
use std::{
    fs::File,
    io::{self, PipeReader, PipeWriter},
    net::{TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::net::{UnixDatagram, UnixListener, UnixStream},
    },
};

use worldports::{AsDescriptor, AsPidfd, Clock, Descriptors, Env, LibraryFd, NoFs, NoNet, NoOs, NoProcesses, NoSignals, RingIssuer};

use crate::Kernel;

/// What `Host`'s parts read from a resource: its descriptor, or [`FOREIGN`](Self::FOREIGN) for
/// a resource with no descriptor (a test double's in-memory file in a world that pairs it with
/// `Host`'s system calls).
///
/// A call given a foreign resource fails with `EBADF`, as Linux answers a descriptor it does not
/// know. A double whose resources may meet `Host`'s parts writes one line per resource and part:
///
/// ```
/// use worldports::AsDescriptor;
/// use worldports_host::{HostDescriptor, LibcOs};
///
/// /// A double's in-memory file.
/// struct MemFile;
/// impl AsDescriptor<LibcOs> for MemFile {
///     fn as_descriptor(&self) -> HostDescriptor<'_> {
///         HostDescriptor::FOREIGN
///     }
/// }
///
/// assert_eq!(MemFile.as_descriptor().fd().unwrap_err().raw_os_error(), Some(libc::EBADF));
/// ```
#[derive(Clone, Copy, Debug)]
pub struct HostDescriptor<'a> {
    fd: Option<BorrowedFd<'a>>,
    stays: StaysNonblocking,
    /// The handle's mark, where the handle keeps one: a check of an unmarked descriptor files its
    /// answer there, so the handle is checked once.
    mark: Option<&'a Mark>,
}

/// Whether the world keeps a descriptor non-blocking: one it made whose calls pass the kernel no
/// per-call no-wait flag (a listener's `accept4`, an eventfd's `write`, a reopened standard
/// input's `read`), so `fcntl_setfl` refuses to make it blocking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum StaysNonblocking {
    /// Unmarked: the world did not make it, or this handle names it without the world's mark.
    /// `fcntl_setfl` and the eventfd writes ask the kernel what the description is, and a handle
    /// that keeps a [`Mark`] files the answer.
    Unchecked,
    /// It stays non-blocking, and is no eventfd: a listener, a reopened standard input.
    Yes,
    /// An eventfd: it stays non-blocking.
    Eventfd,
    /// A signal subscription's eventfd: read with a per-call no-wait flag and written only by the
    /// world's own signal handler, so the program may make it blocking through this handle.
    Free,
    /// No eventfd, and perhaps a socket: whether it listens is asked at each clearing of
    /// `O_NONBLOCK` (one `getsockopt`), as a socket may start listening after it was marked.
    NotEventfd,
    /// Neither a socket nor an eventfd: nothing keeps it non-blocking, and nothing is asked.
    Plain,
}

impl StaysNonblocking {
    /// The mark `Mark` stores as `v`.
    const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Yes,
            2 => Self::Eventfd,
            3 => Self::Free,
            4 => Self::NotEventfd,
            5 => Self::Plain,
            _ => Self::Unchecked,
        }
    }
}

/// A handle's mark, which the first check of an unmarked descriptor fills in.
///
/// `Relaxed` throughout: the mark is a fact of the description that every thread reads from the
/// kernel the same way, and no other data is published with it. A thread that misses a store
/// asks the kernel again, and two racing stores file answers that are both true.
#[derive(Debug)]
pub(crate) struct Mark(AtomicU8);

impl Mark {
    /// A mark holding `stays`.
    pub(crate) const fn new(stays: StaysNonblocking) -> Self {
        Self(AtomicU8::new(stays as u8))
    }

    /// The mark.
    #[inline]
    pub(crate) fn get(&self) -> StaysNonblocking {
        StaysNonblocking::from_u8(self.0.load(Relaxed))
    }
}

impl<'a> HostDescriptor<'a> {
    /// A resource with no descriptor: a call given it fails with `EBADF`.
    pub const FOREIGN: Self = Self {
        fd: None,
        stays: StaysNonblocking::Unchecked,
        mark: None,
    };

    /// Returns the descriptor `fd`.
    #[must_use]
    pub const fn new(fd: BorrowedFd<'a>) -> Self {
        Self::keeping(fd, StaysNonblocking::Unchecked)
    }

    /// The descriptor `fd`, kept non-blocking as `stays` says.
    pub(crate) const fn keeping(fd: BorrowedFd<'a>, stays: StaysNonblocking) -> Self {
        Self { fd: Some(fd), stays, mark: None }
    }

    /// The descriptor `fd`, kept non-blocking as its handle's `mark` says, which a check of it
    /// while unmarked fills in.
    #[inline]
    pub(crate) fn marked(fd: BorrowedFd<'a>, mark: &'a Mark) -> Self {
        Self {
            fd: Some(fd),
            stays: mark.get(),
            mark: Some(mark),
        }
    }

    /// Returns the descriptor.
    ///
    /// # Errors
    ///
    /// `EBADF` for a [`FOREIGN`](Self::FOREIGN) resource.
    #[inline]
    pub fn fd(self) -> io::Result<BorrowedFd<'a>> {
        self.fd.ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))
    }

    /// Whether the world keeps the descriptor non-blocking.
    pub(crate) const fn stays_nonblocking(self) -> StaysNonblocking {
        self.stays
    }

    /// Files `stays`, the kernel's answer for an unmarked descriptor, in its handle's mark, if
    /// the handle keeps one.
    pub(crate) fn learn(self, stays: StaysNonblocking) {
        if let Some(mark) = self.mark
            && self.stays == StaysNonblocking::Unchecked
        {
            mark.0.store(stays as u8, Relaxed);
        }
    }
}

/// The descriptor's number, or `foreign`: a call's detail as a kernel is told it.
impl fmt::Display for HostDescriptor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.fd {
            Some(fd) => write!(f, "fd {}", fd.as_raw_fd()),
            None => f.write_str("foreign"),
        }
    }
}

/// Writes `Descriptors` for one of `Host`'s parts, and `AsDescriptor` of it for every descriptor
/// type: std's, and `Host`'s own resources.
macro_rules! host_descriptors {
    ([$($g:tt)*] $part:ty) => {
        impl<$($g)*> Descriptors for $part {
            type Descriptor<'a> = HostDescriptor<'a> where Self: 'a;
            #[inline]
            fn library_descriptor<'a>(fd: &'a LibraryFd<'_>) -> HostDescriptor<'a> {
                HostDescriptor::new(fd.as_fd())
            }
        }
        host_descriptors!(@each [$($g)*] $part; File, OwnedFd, BorrowedFd<'_>, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter,
            crate::StdDir);
        host_descriptors!(@kernel [$($g)*] $part; PosixRegion, LibcTcpStream, LibcUdpSocket, LibcUnixStream,
            LibcUnixSeqpacket, LibcReceivedSocket, LibcPhc, LibcPoller, LibcChild, LibcPipeWriter, LibcPidfd, LibcXdpRx, LibcXdpTx);
        impl<R: Kernel, I: RingIssuer, $($g)*> AsDescriptor<$part> for crate::LibcRing<R, I> {
            #[inline]
            fn as_descriptor(&self) -> HostDescriptor<'_> {
                HostDescriptor::new(self.as_fd())
            }
        }
        // A subscription names its eventfd only in the process that claimed it; an eventfd, a
        // listener and a reader of its own description stay non-blocking; a descriptor and a
        // received one keep the mark a check of them files.
        host_descriptors!(@own [$($g)*] $part; LibcSubscription, LibcFd, LibcReceivedFd, LibcTcpListener, LibcUnixStreamListener, LibcUnixSeqpacketListener, LibcPipeReader);
    };
    (@own [$($g:tt)*] $part:ty; $res:ident $(, $rest:ident)*) => {
        impl<R: Kernel, $($g)*> AsDescriptor<$part> for crate::$res<R> {
            #[inline]
            fn as_descriptor(&self) -> HostDescriptor<'_> {
                self.host_descriptor()
            }
        }
        host_descriptors!(@own [$($g)*] $part; $($rest),*);
    };
    (@own [$($g:tt)*] $part:ty;) => {};
    (@each [$($g:tt)*] $part:ty; $res:ty $(, $rest:ty)*) => {
        impl<$($g)*> AsDescriptor<$part> for $res {
            #[inline]
            fn as_descriptor(&self) -> HostDescriptor<'_> {
                HostDescriptor::new(self.as_fd())
            }
        }
        host_descriptors!(@each [$($g)*] $part; $($rest),*);
    };
    (@each [$($g:tt)*] $part:ty;) => {};
    (@kernel [$($g:tt)*] $part:ty; $res:ident $(, $rest:ident)*) => {
        impl<R: Kernel, $($g)*> AsDescriptor<$part> for crate::$res<R> {
            #[inline]
            fn as_descriptor(&self) -> HostDescriptor<'_> {
                HostDescriptor::new(self.as_fd())
            }
        }
        host_descriptors!(@kernel [$($g)*] $part; $($rest),*);
    };
    (@kernel [$($g:tt)*] $part:ty;) => {};
}

host_descriptors!([K: Kernel] crate::StdFs<K>);
host_descriptors!([C: Clock, K: Kernel] crate::LibcOs<C, K>);
host_descriptors!([K: Kernel] crate::PosixShm<K>);
host_descriptors!([C: Clock, K: Kernel] crate::LibcNet<C, K>);
host_descriptors!([C: Clock, K: Kernel, E: Env + 'static] crate::LibcProcesses<C, K, E>);
host_descriptors!([C: Clock, K: Kernel] crate::LibcSignals<C, K>);

/// Writes `AsPidfd` of `Host`'s process descriptors (a child, a pidfd of `Os`) for a signals
/// part: the descriptors `pidfd_send_signal` takes.
macro_rules! pidfds {
    ($([$($g:tt)*] $part:ty),*) => {
        $(
            impl<R: Kernel, $($g)*> AsPidfd<$part> for crate::LibcChild<R> {}
            impl<R: Kernel, $($g)*> AsPidfd<$part> for crate::LibcPidfd<R> {}
        )*
    };
}

pidfds!([C: Clock, K: Kernel] crate::LibcSignals<C, K>, [] NoSignals);

/// Writes `AsDescriptor` of a contract stand-in for every resource type of `Host`'s own, so a
/// world of `Host`'s parts takes the stand-in in one line (`parts! { net: NoNet }`); the contract
/// writes std's.
macro_rules! stand_in_descriptors {
    ($part:ty; [$($kernel:ident),*]) => {
        $(impl<R: Kernel> AsDescriptor<$part> for crate::$kernel<R> {
            #[inline]
            fn as_descriptor(&self) {}
        })*
        impl<R: Kernel, I: RingIssuer> AsDescriptor<$part> for crate::LibcRing<R, I> {
            #[inline]
            fn as_descriptor(&self) {}
        }
    };
}

impl AsDescriptor<NoFs> for crate::StdDir {
    #[inline]
    fn as_descriptor(&self) {}
}

impl AsDescriptor<NoOs> for crate::StdDir {
    #[inline]
    fn as_descriptor(&self) {}
}

impl AsDescriptor<NoNet> for crate::StdDir {
    #[inline]
    fn as_descriptor(&self) {}
}

impl AsDescriptor<NoProcesses> for crate::StdDir {
    #[inline]
    fn as_descriptor(&self) {}
}

impl AsDescriptor<NoSignals> for crate::StdDir {
    #[inline]
    fn as_descriptor(&self) {}
}

stand_in_descriptors!(NoNet; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
stand_in_descriptors!(NoProcesses; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
stand_in_descriptors!(NoSignals; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
stand_in_descriptors!(NoFs; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
stand_in_descriptors!(NoOs; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
