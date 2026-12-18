//! A part that wraps another part's `recv_fds`: it must make the inner cut its own, and
//! `conformance::fds_truncation` catches one that forwards the inner error unchanged.

use std::{
    fs::File,
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
};

use worldports::{
    AsDescriptor, AsSocket, Clock, Descriptors, Fd, FdsTruncated, Interest, Leak, LibraryFd, Net, Readiness, Scheduled, Threads, Timestamp,
    conformance::{CutIncoherence, fds_truncation},
};
use worldports_host::{
    HostDescriptor, Kernel, LibcChild, LibcFd, LibcNet, LibcOs, LibcPidfd, LibcPipeReader, LibcPipeWriter, LibcReceivedFd, LibcReceivedSocket, LibcSubscription, LibcTcpListener, LibcTcpStream,
    LibcUdpSocket, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcUnixStream, LibcUnixStreamListener, PosixRegion, StdDir, StdFs, parts,
};

/// A network forwarding to `LibcNet` with a received descriptor type of its own, as a simulator
/// over a real kernel does. With `REWRAPS` it makes a cut `recv_fds` its own with
/// `FdsTruncated::rewrap`; without, it forwards the inner error unchanged.
#[derive(Clone, Copy, Debug)]
struct Wrapping<const REWRAPS: bool>(LibcNet);

/// A received descriptor of the wrapping part: the inner part's, under the wrapper's type.
#[derive(Debug)]
struct Own(LibcReceivedFd);

impl Leak for Own {}
impl Fd for Own {}

impl<const R: bool> Descriptors for Wrapping<R> {
    type Descriptor<'a> = HostDescriptor<'a>;
    fn library_descriptor<'a>(fd: &'a LibraryFd<'_>) -> HostDescriptor<'a> {
        HostDescriptor::new(fd.as_fd())
    }
}

/// Makes each resource a descriptor of the wrapper, and each socket a socket of it.
macro_rules! descriptors {
    (sockets: [$($socket:ty),*], others: [$($other:ty),*]) => {
        $(
            impl<const R: bool> AsSocket<Wrapping<R>> for $socket {}
        )*
        $(
            impl<const R: bool> AsDescriptor<Wrapping<R>> for $socket {
                fn as_descriptor(&self) -> HostDescriptor<'_> {
                    HostDescriptor::new(self.as_fd())
                }
            }
        )*
        $(
            impl<const R: bool> AsDescriptor<Wrapping<R>> for $other {
                fn as_descriptor(&self) -> HostDescriptor<'_> {
                    HostDescriptor::new(self.as_fd())
                }
            }
        )*
    };
}

descriptors! {
    sockets: [LibcTcpStream, LibcTcpListener, LibcUdpSocket, LibcUnixStream, LibcUnixStreamListener, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcReceivedSocket],
    others: [File, StdDir, LibcFd, PosixRegion, Own, LibcChild, LibcPipeReader, LibcPipeWriter, LibcPidfd]
}

/// A subscription names its eventfd as `Host`'s parts read it: none in a forked child.
impl<const R: bool> AsDescriptor<Wrapping<R>> for LibcSubscription {
    fn as_descriptor(&self) -> HostDescriptor<'_> {
        AsDescriptor::<LibcOs>::as_descriptor(self)
    }
}

impl<C: Clock, K: Kernel> AsDescriptor<LibcOs<C, K>> for Own {
    fn as_descriptor(&self) -> HostDescriptor<'_> {
        HostDescriptor::new(self.as_fd())
    }
}

impl AsDescriptor<StdFs> for Own {
    fn as_descriptor(&self) -> HostDescriptor<'_> {
        HostDescriptor::new(self.as_fd())
    }
}

impl AsFd for Own {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl<T: Threads, const R: bool> Scheduled<T> for Wrapping<R> where LibcNet: Scheduled<T> {}

/// A descriptor named to the wrapper, passed on to the inner part.
struct Inner<'a, const R: bool>(&'a (dyn AsDescriptor<Wrapping<R>> + Sync));

impl<const R: bool> AsDescriptor<LibcNet> for Inner<'_, R> {
    fn as_descriptor(&self) -> HostDescriptor<'_> {
        self.0.as_descriptor()
    }
}

impl<const REWRAPS: bool> Net for Wrapping<REWRAPS> {
    type TcpStream = LibcTcpStream;
    type TcpListener = LibcTcpListener;
    type UdpSocket = LibcUdpSocket;
    type UnixStream = LibcUnixStream;
    type UnixStreamListener = LibcUnixStreamListener;
    type UnixSeqpacket = LibcUnixSeqpacket;
    type UnixSeqpacketListener = LibcUnixSeqpacketListener;
    type ReceivedFd = Own;
    type ReceivedSocket = LibcReceivedSocket;
    type Phc = Own;
    type Lookup = worldports::Never;
    type XdpUmem = worldports::Never;
    type XdpRx = worldports::Never;
    type XdpTx = worldports::Never;

    fn now(&self) -> Timestamp {
        self.0.now()
    }

    fn unix_seqpacket_pair(&self) -> io::Result<(LibcUnixSeqpacket, LibcUnixSeqpacket)> {
        self.0.unix_seqpacket_pair()
    }

    fn send_fds(&self, s: &LibcUnixSeqpacket, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>> {
        let inner: Vec<Inner<'_, REWRAPS>> = fds.iter().map(|fd| Inner(*fd)).collect();
        let named: Vec<&(dyn AsDescriptor<LibcNet> + Sync)> = inner.iter().map(|fd| fd as &(dyn AsDescriptor<LibcNet> + Sync)).collect();
        self.0.send_fds(s, &named, bytes)
    }

    fn recv_fds(&self, s: &LibcUnixSeqpacket, buf: &mut [u8], max_fds: usize) -> io::Result<Option<(usize, Vec<Own>)>> {
        let answer = self.0.recv_fds(s, buf, max_fds).map(|r| r.map(|(n, fds)| (n, fds.into_iter().map(Own).collect())));
        if REWRAPS { answer.map_err(|e| FdsTruncated::rewrap(e, Own)) } else { answer }
    }

    fn poll_by(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest, deadline: Timestamp) -> io::Result<Option<Readiness>> {
        let fd = s.as_descriptor().fd()?;
        // SAFETY: `fd` is `s`'s descriptor, open while `s` is borrowed for this call.
        let library = unsafe { LibraryFd::borrow_raw(fd.as_raw_fd()) };
        self.0.poll_by(&library, interest, deadline)
    }
}

/// A wrapper that forwards the inner cut unchanged is caught: its error holds the inner part's
/// descriptors, which no caller downcasting by the wrapper's own received type finds.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_wrapper_forwarding_the_inner_cut_is_caught() {
    let broken = fds_truncation(&parts! { net: Wrapping::<false>(LibcNet) }).expect_err("the inner cut, forwarded");
    assert!(matches!(broken, CutIncoherence::NotOwn(_)), "{broken}");
    assert!(broken.to_string().contains("`FdsTruncated::rewrap`"), "{broken}");
}

/// A wrapper that rewraps the cut answers it as its own.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_rewrapping_wrapper_answers_its_own_cut() {
    fds_truncation(&parts! { net: Wrapping::<true>(LibcNet) }).expect("the wrapper's rewrapped cut");
}
