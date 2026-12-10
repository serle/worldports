//! `HostDescriptor`: what `Host`'s parts read from a resource named in a call, a borrowed
//! descriptor or none.

use core::fmt;
use std::{
    fs::File,
    io::{self, PipeReader, PipeWriter},
    net::{TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::net::{UnixDatagram, UnixListener, UnixStream},
    },
};

use worldports::{AsDescriptor, AsPidfd, Clock, Descriptors, LibraryFd, NoNet, NoProcesses, NoSignals};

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
pub struct HostDescriptor<'a>(Option<BorrowedFd<'a>>);

impl<'a> HostDescriptor<'a> {
    /// A resource with no descriptor: a call given it fails with `EBADF`.
    pub const FOREIGN: Self = Self(None);

    /// Returns the descriptor `fd`.
    #[must_use]
    pub const fn new(fd: BorrowedFd<'a>) -> Self {
        Self(Some(fd))
    }

    /// Returns the descriptor.
    ///
    /// # Errors
    ///
    /// `EBADF` for a [`FOREIGN`](Self::FOREIGN) resource.
    #[inline]
    pub fn fd(self) -> io::Result<BorrowedFd<'a>> {
        self.0.ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))
    }
}

/// The descriptor's number, or `foreign`: a call's detail as a kernel is told it.
impl fmt::Display for HostDescriptor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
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
        host_descriptors!(@kernel [$($g)*] $part; LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener,
            LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcRing, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd);
        // A subscription names its eventfd only in the process that claimed it.
        impl<R: Kernel, $($g)*> AsDescriptor<$part> for crate::LibcSubscription<R> {
            #[inline]
            fn as_descriptor(&self) -> HostDescriptor<'_> {
                self.host_descriptor()
            }
        }
    };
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
host_descriptors!([C: Clock, K: Kernel] crate::LibcProcesses<C, K>);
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
    };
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

stand_in_descriptors!(NoNet; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcRing, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
stand_in_descriptors!(NoProcesses; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcRing, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
stand_in_descriptors!(NoSignals; [LibcFd, PosixRegion, LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedFd, LibcReceivedSocket, LibcPhc, LibcPoller, LibcRing, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd, LibcSubscription]);
