//! `HostDescriptor`: what `Host`'s parts read from a resource named in a call, a borrowed
//! descriptor or none.
//!
//! Design: .notes/design/WORLDPORTS.md §01b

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

use worldports::{AsDescriptor, Clock, Descriptors};

use crate::{HostWorker, Kernel};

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
        }
        host_descriptors!(@each [$($g)*] $part; File, OwnedFd, BorrowedFd<'_>, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter,
            crate::StdDir);
        host_descriptors!(@kernel [$($g)*] $part; LibcFd, LibcSocket, PosixRegion);
        impl<W: Clock, $($g)*> AsDescriptor<$part> for HostWorker<W> {
            #[inline]
            fn as_descriptor(&self) -> HostDescriptor<'_> {
                HostDescriptor::new(self.as_fd())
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

host_descriptors!([] crate::StdFs);
host_descriptors!([C: Clock, K: Kernel] crate::LibcOs<C, K>);
host_descriptors!([K: Kernel] crate::PosixShm<K>);
