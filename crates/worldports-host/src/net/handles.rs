//! `LibcNet`'s handles: one type per kind of socket, each a descriptor closed through its kernel
//! when dropped, with no methods of its own.

use core::fmt;
use std::{
    net::{TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::net::{UnixDatagram, UnixListener, UnixStream},
    },
};

use worldports::{AsSocket, Clock, Fd, Leak};

use super::LibcNet;
use crate::{HostDescriptor, Kernel, LibcFd, Linux, descriptor::StaysNonblocking};

/// Writes a handle: the type over `LibcFd<K>`, its `Debug`, `AsFd` and `Leak`, and whether it
/// is a socket of `LibcNet`.
macro_rules! handles {
    ($($(#[$doc:meta])* $name:ident: $leak:ident $(, $socket:ident)?;)*) => {$(
        $(#[$doc])*
        #[repr(transparent)]
        pub struct $name<K: Kernel = Linux>(pub(super) LibcFd<K>);
        impl<K: Kernel> fmt::Debug for $name<K> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0.as_fd().as_raw_fd())
            }
        }
        impl<K: Kernel> AsFd for $name<K> {
            #[inline]
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.0.as_fd()
            }
        }
        impl<K: Kernel> Leak for $name<K> {
            /// Tells the kernel the descriptor is kept ([`Kernel::leak`]), then forgets it, open.
            #[track_caller]
            fn leak(self) {
                handles!(@leak $leak self.0);
            }
        }
        $(handles!(@$socket $name);)?
    )*};
    (@leak socket $fd:expr) => { $fd.leak_socket() };
    (@leak fd $fd:expr) => { Leak::leak($fd) };
    (@socket $name:ident) => {
        impl<C: Clock, K: Kernel, K2: Kernel> AsSocket<LibcNet<C, K>> for $name<K2> {}
    };
}

handles! {
    /// A TCP connection [`LibcNet`](struct@LibcNet) made or accepted.
    LibcTcpStream: socket, socket;
    /// A TCP listener.
    LibcTcpListener: socket, socket;
    /// A UDP socket.
    LibcUdpSocket: socket, socket;
    /// A Unix stream socket.
    LibcUnixStream: socket, socket;
    /// A Unix stream listener.
    LibcUnixStreamListener: socket, socket;
    /// A Unix sequenced-packet socket, which carries descriptors.
    LibcUnixSeqpacket: socket, socket;
    /// A Unix sequenced-packet listener.
    LibcUnixSeqpacketListener: socket, socket;
    /// A descriptor `recv_fds` took, of any kind.
    LibcReceivedFd: fd;
    /// A received descriptor `received_socket` checked to be a socket.
    LibcReceivedSocket: socket, socket;
    /// A card's hardware clock `phc_open` opened, read-only.
    LibcPhc: fd;
}

impl<K: Kernel> Fd for LibcReceivedFd<K> {}

impl<K: Kernel> LibcReceivedFd<K> {
    /// The descriptor `Host`'s parts read, with the mark a check of its kind files.
    pub(crate) fn host_descriptor(&self) -> HostDescriptor<'_> {
        self.0.host_descriptor()
    }
}

/// Writes how `Host`'s parts read a listener: a descriptor the world keeps non-blocking, as
/// `accept4(2)` takes no per-call no-wait flag.
macro_rules! listeners {
    ($($name:ident),*) => {$(
        impl<K: Kernel> $name<K> {
            /// The descriptor `Host`'s parts read, kept non-blocking.
            pub(crate) fn host_descriptor(&self) -> HostDescriptor<'_> {
                HostDescriptor::keeping(self.as_fd(), StaysNonblocking::Yes)
            }
        }
    )*};
}

listeners!(LibcTcpListener, LibcUnixStreamListener, LibcUnixSeqpacketListener);

/// std's sockets are sockets of `LibcNet`: a program that made one outside the world names it to
/// the socket calls.
macro_rules! std_sockets {
    ($($ty:ty),*) => {$(
        impl<C: Clock, K: Kernel> AsSocket<LibcNet<C, K>> for $ty {}
    )*};
}

std_sockets!(TcpStream, TcpListener, UdpSocket, UnixStream, UnixListener, UnixDatagram);
