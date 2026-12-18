//! The provided `_by` forms end at their deadline on a socket that stays ready while its look
//! finds nothing: they read the deadline themselves, never trusting `poll_by` alone. A wait that
//! reaches the deadline is followed by one last look, a `poll` for `tcp_connect_by`.

use core::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use std::{io, net::SocketAddr, sync::Arc};

use super::{Interest, Net, Readiness, SockOpt};
use crate::{AsDescriptor, AsSocket, Descriptors, Leak, LibraryFd, Never, Timestamp};

/// A network whose every socket is always readable and never has a message, and whose clock
/// moves 1 ms each time it is read.
#[derive(Clone, Debug, Default)]
struct StaysReady {
    now: Arc<AtomicU64>,
    polls: Arc<AtomicU64>,
}

/// The one socket of [`StaysReady`].
struct Sock;

impl Descriptors for StaysReady {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

impl AsDescriptor<StaysReady> for Sock {
    fn as_descriptor(&self) {}
}

impl AsSocket<StaysReady> for Sock {}

impl Net for StaysReady {
    type TcpStream = Never;
    type TcpListener = Never;
    type UdpSocket = Never;
    type UnixStream = Never;
    type Lookup = Never;
    type UnixStreamListener = Never;
    type UnixSeqpacket = Never;
    type UnixSeqpacketListener = Never;
    type ReceivedFd = Never;
    type ReceivedSocket = Never;
    type Phc = Never;
    type XdpUmem = Never;
    type XdpRx = Never;
    type XdpTx = Never;

    fn now(&self) -> Timestamp {
        Timestamp::from_nanos(self.now.fetch_add(1_000_000, Ordering::Relaxed))
    }

    fn recv(&self, _: &(impl AsSocket<Self> + ?Sized), _: &mut [u8]) -> io::Result<Option<usize>> {
        Ok(None)
    }

    fn poll_by(&self, _: &(impl AsSocket<Self> + ?Sized), interest: Interest, _: Timestamp) -> io::Result<Option<Readiness>> {
        assert!(self.polls.fetch_add(1, Ordering::Relaxed) < 10_000, "the loop never read its deadline");
        Ok(Some(Readiness::from_bits_truncate(interest.bits())))
    }
}

#[test]
fn a_wait_on_a_socket_that_stays_ready_ends_at_its_deadline() {
    let net = StaysReady::default();
    let deadline = Timestamp::ZERO + Duration::from_millis(10);
    assert_eq!(net.recv_by(&Sock, &mut [0; 8], deadline).expect("no error"), None);
    assert!(net.polls.load(Ordering::Relaxed) <= 10, "one look per clock reading before the deadline");
}

/// A network whose wait always reaches its deadline, and whose message arrives as the wait ends:
/// the first look finds nothing, every later one finds 4 bytes.
#[derive(Clone, Debug, Default)]
struct ArrivesAtTheDeadline {
    looks: Arc<AtomicU64>,
}

impl Descriptors for ArrivesAtTheDeadline {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

impl AsDescriptor<ArrivesAtTheDeadline> for Sock {
    fn as_descriptor(&self) {}
}

impl AsSocket<ArrivesAtTheDeadline> for Sock {}

impl Net for ArrivesAtTheDeadline {
    type TcpStream = Never;
    type TcpListener = Never;
    type UdpSocket = Never;
    type UnixStream = Never;
    type Lookup = Never;
    type UnixStreamListener = Never;
    type UnixSeqpacket = Never;
    type UnixSeqpacketListener = Never;
    type ReceivedFd = Never;
    type ReceivedSocket = Never;
    type Phc = Never;
    type XdpUmem = Never;
    type XdpRx = Never;
    type XdpTx = Never;

    fn now(&self) -> Timestamp {
        Timestamp::ZERO
    }

    fn recv(&self, _: &(impl AsSocket<Self> + ?Sized), _: &mut [u8]) -> io::Result<Option<usize>> {
        Ok((self.looks.fetch_add(1, Ordering::Relaxed) > 0).then_some(4))
    }

    fn poll_by(&self, _: &(impl AsSocket<Self> + ?Sized), _: Interest, _: Timestamp) -> io::Result<Option<Readiness>> {
        Ok(None)
    }
}

#[test]
fn a_wait_that_reaches_its_deadline_looks_once_more() {
    let net = ArrivesAtTheDeadline::default();
    let deadline = Timestamp::ZERO + Duration::from_millis(10);
    assert_eq!(net.recv_by(&Sock, &mut [0; 8], deadline).expect("no error"), Some(4));
    assert_eq!(net.looks.load(Ordering::Relaxed), 2, "a look before the wait, and one at its deadline");
}

/// A network whose handshake completes as the wait for it reaches its deadline: `poll_by` finds
/// the socket not yet writable, every later `poll` finds it writable.
#[derive(Clone, Debug, Default)]
struct ConnectsAtTheDeadline {
    polls: Arc<AtomicU64>,
}

/// The one connection of [`ConnectsAtTheDeadline`].
struct Conn;

impl Leak for Conn {}

impl Descriptors for ConnectsAtTheDeadline {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

impl AsDescriptor<ConnectsAtTheDeadline> for Conn {
    fn as_descriptor(&self) {}
}

impl AsSocket<ConnectsAtTheDeadline> for Conn {}

impl Net for ConnectsAtTheDeadline {
    type TcpStream = Conn;
    type TcpListener = Never;
    type UdpSocket = Never;
    type UnixStream = Never;
    type Lookup = Never;
    type UnixStreamListener = Never;
    type UnixSeqpacket = Never;
    type UnixSeqpacketListener = Never;
    type ReceivedFd = Never;
    type ReceivedSocket = Never;
    type Phc = Never;
    type XdpUmem = Never;
    type XdpRx = Never;
    type XdpTx = Never;

    fn now(&self) -> Timestamp {
        Timestamp::ZERO
    }

    fn tcp_connect_start(&self, _: SocketAddr, _: &[SockOpt]) -> io::Result<Conn> {
        Ok(Conn)
    }

    fn take_error(&self, _: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<io::Error>> {
        Ok(None)
    }

    fn poll(&self, _: &(impl AsSocket<Self> + ?Sized), interest: Interest) -> io::Result<Option<Readiness>> {
        self.polls.fetch_add(1, Ordering::Relaxed);
        Ok(Some(Readiness::from_bits_truncate(interest.bits())))
    }

    fn poll_by(&self, _: &(impl AsSocket<Self> + ?Sized), _: Interest, _: Timestamp) -> io::Result<Option<Readiness>> {
        Ok(None)
    }
}

#[test]
fn a_connect_whose_wait_reaches_its_deadline_looks_once_more() {
    let net = ConnectsAtTheDeadline::default();
    let deadline = Timestamp::ZERO + Duration::from_millis(10);
    let addr = SocketAddr::from(([127, 0, 0, 1], 5912));
    let stream = net.tcp_connect_by(addr, &[], deadline).expect("no error");
    assert!(stream.is_some(), "the handshake that completed at the deadline is answered");
    assert_eq!(net.polls.load(Ordering::Relaxed), 1, "one zero-wait look at the deadline");
}
