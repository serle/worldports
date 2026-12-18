//! The network part: `Net`, its sockets, and the values its calls pass.
//!
//! Every call that can have nothing yet answers `Ok(None)` at once, and its `_by` form waits for
//! something, or the deadline, then answers the same way: it looks once more at the deadline, so
//! what arrived as the wait ended is answered, not `Ok(None)`.

mod caps;
mod caps_calls;
mod devmem;
mod devmem_calls;
mod fact_calls;
mod facts;
mod socket_calls;
mod values;
#[cfg(test)]
mod wait_tests;
mod xdp;
mod xdp_calls;
mod xdp_frames;

use core::{fmt, marker::PhantomData, ops::Range, ptr::NonNull};
use std::{io, net::SocketAddr, path::Path, vec::Vec};

pub use self::facts::{
    Dcb, DcbApp, DcbEts, DcbPfc, EthtoolChannels, EthtoolDrvInfo, EthtoolRingSizes, EthtoolTsInfo, Interface, InterfaceAddr, Link, NetdevQueue, OperState, PhcOffset, QueueBindings, QueueType,
    RdmaDev, RdmaPort, RdmaSys,
};
pub use self::values::{
    Ecn, IpFamily, MtuDiscover, NetAddr, NetStats, NetlinkRefusal, PeerCredentials, PhcTime, RecvMeta, RecvMsg, SendFlags, SendMeta, SendMsg, Shutdown, SockInfo, SockOpt, SocketDomain, SocketKind,
    TcpInfo, TimestampFlags, TxReport, TxStamp, ZeroCopySends,
};
pub use self::{
    caps::{DevlinkHandle, DevlinkInfo, DevlinkPort, DevlinkVersion, EswitchMode, EthtoolFeature, EthtoolRings, PortFlavour, TcpDataSplit, XdpCaps, XdpFeatures, XdpRxMetadata, XskFeatures},
    devmem::{DevmemBinding, DevmemFragment, DevmemTokens},
    xdp::{XdpBind, XdpChunkSize, XdpDesc, XdpMode, XdpOptions, XdpRx, XdpStatistics, XdpTag, XdpTx, XdpUmem, XdpUmemConfig},
    xdp_frames::{Frame, Frames, Outgoing, Received, ReceivedFrame},
};
use self::{caps_calls::caps_calls, devmem_calls::devmem_calls, fact_calls::fact_calls, socket_calls::socket_calls, xdp_calls::xdp_calls};
use super::{AsDescriptor, AsSocket, Descriptors, DmaBuf, Fd, HandBackError, Interest, Leak, Mapped, Readiness, os::fallible, unsupported};
use crate::Timestamp;

/// The network: sockets of every family, the bytes they carry, their options, and the names
/// they resolve.
///
/// Every call has a default answering `ErrorKind::Unsupported`, so a test double implements only
/// the calls its test reaches; the `_by` forms are provided, built from the plain call and
/// [`Net::poll_by`], with one last look once the deadline is reached: the plain call, or for
/// [`Net::tcp_connect_by`], which has none, a [`Net::poll`]. A socket call takes any socket of the
/// part (`&impl AsSocket<Self>`): a file or a pipe is refused by the compiler.
///
/// ```compile_fail
/// use std::io;
///
/// use worldports::{FileOf, World};
///
/// fn misuse<W: World>(w: &W, file: &FileOf<W>) -> io::Result<()> {
///     let mut buf = [0u8; 64];
///     w.net().recv(file, &mut buf)?; // error[E0277]: not a socket of `Net`
///     Ok(())
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a network part: it does not implement `Net`",
    label = "a network part names its socket types and answers the calls its world reaches"
)]
pub trait Net: Descriptors + Clone + Send + Sync + Sized + 'static {
    /// A TCP connection.
    type TcpStream: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A TCP listener, which stays non-blocking: an accept passes the kernel no per-call no-wait
    /// flag, so [`Os::fcntl_setfl`](crate::Os::fcntl_setfl) refuses to make it blocking.
    type TcpListener: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A UDP socket.
    type UdpSocket: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A Unix stream socket (`SOCK_STREAM`).
    type UnixStream: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A Unix stream listener, which stays non-blocking as a TCP listener does.
    type UnixStreamListener: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A Unix sequenced-packet socket (`SOCK_SEQPACKET`), which carries descriptors.
    type UnixSeqpacket: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A Unix sequenced-packet listener, which stays non-blocking as a TCP listener does.
    type UnixSeqpacketListener: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A descriptor `recv_fds` took: of any kind.
    type ReceivedFd: Fd + AsDescriptor<Self>;
    /// A received descriptor checked to be a socket.
    type ReceivedSocket: AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A card's hardware clock, open read-only: a descriptor, not a socket.
    type Phc: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A UMEM: memory lent to the kernel for `AF_XDP` sockets, cut into chunks. A part with no
    /// `AF_XDP` names [`Never`](crate::Never) for the three.
    type XdpUmem: XdpUmem + Leak + Send + Sync + 'static;
    /// The receive half of an `AF_XDP` socket: a socket of the part, with its rx and fill rings.
    type XdpRx: XdpRx + AsSocket<Self> + Leak + Send + Sync + 'static;
    /// The transmit half of an `AF_XDP` socket: a socket of the part, with its tx and completion
    /// rings.
    type XdpTx: XdpTx + AsSocket<Self> + Leak + Send + Sync + 'static;
    /// A name lookup [`Net::resolve_start`] started: inert, and cancelled or given up by its drop.
    type Lookup: fmt::Debug + Send + Sync + 'static;

    /// Resolves `host` to its addresses, each with `port`, in the resolver's order: `Ok(None)` at
    /// the deadline, `NotFound` for a name that does not exist.
    ///
    /// # Errors
    /// `NotFound` for an unknown name; `Forked` in a child forked from a process that has
    /// resolved a name.
    fn resolve_by(&self, host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>> {
        let _ = (host, port, deadline);
        Err(unsupported())
    }

    /// Starts looking `host` up, and returns at once: [`Net::resolve`] asks for its answer. It
    /// gives no descriptor to poll, so an event loop asks again on its timer.
    ///
    /// # Errors
    /// As [`Net::resolve_by`]'s, but for the lookup's own answer.
    fn resolve_start(&self, host: &str, port: u16) -> io::Result<Self::Lookup> {
        let _ = (host, port);
        Err(unsupported())
    }

    /// Returns `lookup`'s addresses, each with its port, in the resolver's order: `Ok(None)` while
    /// it runs, and the same answer at each call once it has ended.
    ///
    /// # Errors
    /// `NotFound` for an unknown name; `Forked` in a child forked since the lookup was started.
    fn resolve(&self, lookup: &Self::Lookup) -> io::Result<Option<Vec<SocketAddr>>> {
        let _ = lookup;
        Err(unsupported())
    }

    /// Returns the counts this part keeps for the whole process.
    fn stats(&self) -> NetStats {
        NetStats::default()
    }

    fact_calls!();

    caps_calls!();

    /// Makes an unconnected TCP socket of `family` with `opts` applied, for a ring to connect.
    ///
    /// # Errors
    /// As `socket(2)` and `setsockopt(2)`.
    fn tcp_socket(&self, family: IpFamily, opts: &[SockOpt]) -> io::Result<Self::TcpStream> {
        let _ = (family, opts);
        Err(unsupported())
    }

    /// Listens for TCP connections on `addr`, with `opts` applied before the bind.
    ///
    /// # Errors
    /// As `socket(2)`, `bind(2)` and `listen(2)`.
    fn tcp_listen(&self, addr: SocketAddr, backlog: u32, opts: &[SockOpt]) -> io::Result<Self::TcpListener> {
        let _ = (addr, backlog, opts);
        Err(unsupported())
    }

    /// Accepts a queued connection and its peer's address: `Ok(None)` while none is queued.
    ///
    /// # Errors
    /// As `accept4(2)`.
    fn tcp_accept(&self, l: &Self::TcpListener) -> io::Result<Option<(Self::TcpStream, NetAddr)>> {
        let _ = l;
        Err(unsupported())
    }

    /// Starts a TCP connection to `addr` and answers the stream while it is still connecting: it
    /// becomes writable when the handshake ends, and [`Net::take_error`] then answers whether it
    /// failed.
    ///
    /// # Errors
    /// As `socket(2)` and `connect(2)`, but for `EINPROGRESS`.
    fn tcp_connect_start(&self, addr: SocketAddr, opts: &[SockOpt]) -> io::Result<Self::TcpStream> {
        let _ = (addr, opts);
        Err(unsupported())
    }

    /// Binds a UDP socket to `addr`, with `opts` applied before the bind.
    ///
    /// # Errors
    /// As `socket(2)` and `bind(2)`.
    fn udp_bind(&self, addr: SocketAddr, opts: &[SockOpt]) -> io::Result<Self::UdpSocket> {
        let _ = (addr, opts);
        Err(unsupported())
    }

    /// Sets a UDP socket's peer: `send` then sends to it, and `recv` hears only it.
    ///
    /// # Errors
    /// As `connect(2)`.
    fn udp_connect(&self, s: &Self::UdpSocket, peer: SocketAddr) -> io::Result<()> {
        let _ = (s, peer);
        Err(unsupported())
    }

    /// Listens for Unix stream connections at `path`.
    ///
    /// # Errors
    /// As `socket(2)`, `bind(2)` and `listen(2)`.
    fn unix_stream_listen(&self, path: &Path, backlog: u32, opts: &[SockOpt]) -> io::Result<Self::UnixStreamListener> {
        let _ = (path, backlog, opts);
        Err(unsupported())
    }

    /// Accepts a queued Unix stream connection: `Ok(None)` while none is queued.
    ///
    /// # Errors
    /// As `accept4(2)`.
    fn unix_stream_accept(&self, l: &Self::UnixStreamListener) -> io::Result<Option<(Self::UnixStream, NetAddr)>> {
        let _ = l;
        Err(unsupported())
    }

    /// Connects to the Unix stream listener at `path`: `Ok(None)` while its backlog is full.
    ///
    /// # Errors
    /// As `connect(2)`.
    fn unix_stream_connect(&self, path: &Path, opts: &[SockOpt]) -> io::Result<Option<Self::UnixStream>> {
        let _ = (path, opts);
        Err(unsupported())
    }

    /// Returns two connected Unix stream sockets.
    ///
    /// # Errors
    /// As `socketpair(2)`.
    fn unix_stream_pair(&self) -> io::Result<(Self::UnixStream, Self::UnixStream)> {
        Err(unsupported())
    }

    /// Listens for Unix sequenced-packet connections at `path`.
    ///
    /// # Errors
    /// As `socket(2)`, `bind(2)` and `listen(2)`.
    fn unix_seqpacket_listen(&self, path: &Path, backlog: u32, opts: &[SockOpt]) -> io::Result<Self::UnixSeqpacketListener> {
        let _ = (path, backlog, opts);
        Err(unsupported())
    }

    /// Accepts a queued Unix sequenced-packet connection: `Ok(None)` while none is queued.
    ///
    /// # Errors
    /// As `accept4(2)`.
    fn unix_seqpacket_accept(&self, l: &Self::UnixSeqpacketListener) -> io::Result<Option<(Self::UnixSeqpacket, NetAddr)>> {
        let _ = l;
        Err(unsupported())
    }

    /// Connects to the Unix sequenced-packet listener at `path`: `Ok(None)` while its backlog is
    /// full.
    ///
    /// # Errors
    /// As `connect(2)`.
    fn unix_seqpacket_connect(&self, path: &Path, opts: &[SockOpt]) -> io::Result<Option<Self::UnixSeqpacket>> {
        let _ = (path, opts);
        Err(unsupported())
    }

    /// Returns two connected Unix sequenced-packet sockets.
    ///
    /// # Errors
    /// As `socketpair(2)`.
    fn unix_seqpacket_pair(&self) -> io::Result<(Self::UnixSeqpacket, Self::UnixSeqpacket)> {
        Err(unsupported())
    }

    /// Sends `buf` on a connected socket: the count sent, which may be short; `Ok(None)` while
    /// the send buffer is full.
    ///
    /// # Errors
    /// As `send(2)`; `BrokenPipe` to a closed peer.
    fn send(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8]) -> io::Result<Option<usize>> {
        let _ = (s, buf);
        Err(unsupported())
    }

    /// Receives into `buf`: the count read; `Ok(Some(0))` when a stream's peer closed or `buf` is
    /// empty (the call is still made); `Ok(None)` while nothing has arrived.
    ///
    /// # Errors
    /// As `recv(2)`.
    fn recv(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8]) -> io::Result<Option<usize>> {
        let _ = (s, buf);
        Err(unsupported())
    }

    /// Sends one datagram to `to`: `Ok(None)` while the send buffer is full.
    ///
    /// # Errors
    /// As `sendto(2)`.
    fn send_to(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], to: SocketAddr) -> io::Result<Option<usize>> {
        let _ = (s, buf, to);
        Err(unsupported())
    }

    /// Receives one datagram and its sender: `Ok(None)` while none has arrived.
    ///
    /// # Errors
    /// As `recvfrom(2)`.
    fn recv_from(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8]) -> io::Result<Option<(usize, NetAddr)>> {
        let _ = (s, buf);
        Err(unsupported())
    }

    /// Sends one message with its metadata: `Ok(None)` while the send buffer is full.
    ///
    /// # Errors
    /// As `sendmsg(2)`.
    fn send_msg(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &SendMsg<'_>) -> io::Result<Option<usize>> {
        let _ = (s, msg);
        Err(unsupported())
    }

    /// Receives one message and what arrived beside it into `msg.meta`: `Ok(None)` while none
    /// has arrived.
    ///
    /// # Errors
    /// As `recvmsg(2)`.
    fn recv_msg(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &mut RecvMsg<'_>) -> io::Result<Option<usize>> {
        let _ = (s, msg);
        Err(unsupported())
    }

    /// Sends several messages in one call: the count of messages sent; `Ok(None)` while the
    /// send buffer is full.
    ///
    /// # Errors
    /// As `sendmmsg(2)`.
    fn send_batch(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &[SendMsg<'_>]) -> io::Result<Option<usize>> {
        let _ = (s, msgs);
        Err(unsupported())
    }

    /// Receives several messages in one call: the count of messages received, each with its
    /// `meta.len`; `Ok(None)` while none has arrived.
    ///
    /// # Errors
    /// As `recvmmsg(2)`.
    fn recv_batch(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &mut [RecvMsg<'_>]) -> io::Result<Option<usize>> {
        let _ = (s, msgs);
        Err(unsupported())
    }

    /// Sends `bytes` with the descriptors `fds` attached: the count of bytes sent; `Ok(None)`
    /// while the send buffer is full.
    ///
    /// # Errors
    /// As `sendmsg(2)` with `SCM_RIGHTS`.
    fn send_fds(&self, s: &Self::UnixSeqpacket, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>> {
        let _ = (s, fds, bytes);
        Err(unsupported())
    }

    /// Receives a message and the descriptors attached, at most `max_fds` of them: `Ok(None)`
    /// while none has arrived.
    ///
    /// # Errors
    /// As `recvmsg(2)`; [`FdsTruncated`](crate::FdsTruncated) of `Self::ReceivedFd`, holding
    /// every descriptor that arrived, when the message carried more than `max_fds` descriptors
    /// or more bytes than `buf` holds.
    fn recv_fds(&self, s: &Self::UnixSeqpacket, buf: &mut [u8], max_fds: usize) -> io::Result<Option<(usize, Vec<Self::ReceivedFd>)>> {
        let _ = (s, buf, max_fds);
        Err(unsupported())
    }

    /// Sends `bytes` on a stream with the descriptors `fds` attached to the first of them: the
    /// count of bytes sent, which may be short (every descriptor has then gone); `Ok(None)`
    /// while the send buffer is full, and nothing has gone.
    ///
    /// # Errors
    /// As `sendmsg(2)` with `SCM_RIGHTS`; `EINVAL` for descriptors with no byte to carry them,
    /// which a stream would drop in silence.
    fn unix_stream_send_fds(&self, s: &Self::UnixStream, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>> {
        let _ = (s, fds, bytes);
        Err(unsupported())
    }

    /// Receives bytes of a stream, and appends the descriptors attached to them to `fds`, into
    /// its spare capacity: `fds` is never grown. Answers as [`Net::recv`] does. One receive joins
    /// the bytes of several sends and ends after a send that carried descriptors, which come
    /// with the first of its bytes to be read.
    ///
    /// # Errors
    /// As `recvmsg(2)`; [`FdsTruncated`](crate::FdsTruncated) of `Self::ReceivedFd` when more
    /// descriptors came than `fds` has room for: its bytes are in `buf`, it holds the descriptors
    /// that arrived (dropping it closes them), the rest are lost, and `fds` is unchanged.
    fn unix_stream_recv_fds(&self, s: &Self::UnixStream, buf: &mut [u8], fds: &mut Vec<Self::ReceivedFd>) -> io::Result<Option<usize>> {
        let _ = (s, buf, fds);
        Err(unsupported())
    }

    /// Checks that a received descriptor is a socket, and keeps it as one.
    ///
    /// # Errors
    /// `InvalidInput`, with the descriptor handed back, when it is not a socket.
    fn received_socket(&self, fd: Self::ReceivedFd) -> Result<Self::ReceivedSocket, HandBackError<Self::ReceivedFd>> {
        Err(HandBackError { error: unsupported(), value: fd })
    }

    /// Checks whether a borrowed descriptor is a socket: a view of it that the socket calls take,
    /// or `None` when it is not one.
    ///
    /// # Errors
    /// As `getsockopt(2)`.
    fn socket_of<'a>(&self, fd: &'a (dyn AsDescriptor<Self> + Sync)) -> io::Result<Option<SocketView<'a, Self>>> {
        let _ = fd;
        Err(unsupported())
    }

    /// Takes the next report of the socket's error queue: a transmit timestamp or zero-copy sends
    /// done; `Ok(None)` while there is none.
    ///
    /// # Errors
    /// As `recvmsg(2)` with `MSG_ERRQUEUE`; `InvalidInput` for a socket with no error queue (a
    /// Unix socket). An entry that is neither (an ICMP error, with `IP_RECVERR` on) answers
    /// its error. With the queue empty, a pending socket error (a
    /// connected UDP socket's peer refused) answers that error and clears it, as `SO_ERROR`
    /// does, so [`Net::recv_errqueue_by`] ends on it instead of waiting on a socket the error
    /// keeps ready.
    fn recv_errqueue(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<TxReport>> {
        let _ = s;
        Err(unsupported())
    }

    /// Sets one socket option.
    ///
    /// # Errors
    /// As `setsockopt(2)`.
    fn setsockopt(&self, s: &(impl AsSocket<Self> + ?Sized), opt: SockOpt) -> io::Result<()> {
        let _ = (s, opt);
        Err(unsupported())
    }

    socket_calls!();

    /// Takes the socket's pending error (`SO_ERROR`): a failed connect's reason.
    ///
    /// # Errors
    /// As `getsockopt(2)`.
    fn take_error(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<io::Error>> {
        let _ = s;
        Err(unsupported())
    }

    /// Closes one or both directions of a connection.
    ///
    /// # Errors
    /// As `shutdown(2)`.
    fn shutdown(&self, s: &(impl AsSocket<Self> + ?Sized), how: Shutdown) -> io::Result<()> {
        let _ = (s, how);
        Err(unsupported())
    }

    /// Looks at the socket's readiness for `interest`: `Ok(None)` while it is ready for none of
    /// it. An error or a hang-up is reported whatever the interest.
    ///
    /// # Errors
    /// `InvalidInput` for `EDGE` or `ONESHOT`, which only a poller has.
    fn poll(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest) -> io::Result<Option<Readiness>> {
        let _ = (s, interest);
        Err(unsupported())
    }

    xdp_calls!();

    devmem_calls!();

    /// Returns the time on the clock this part reads its deadlines on. Every provided `_by` form
    /// reads it on each pass of its loop, so a socket that stays ready while its look finds
    /// nothing (a pending error) never holds the call past its deadline.
    fn now(&self) -> Timestamp;

    /// Waits until the socket is ready for `interest`, or the deadline: `Ok(None)` at the
    /// deadline.
    ///
    /// # Errors
    /// As [`Net::poll`].
    fn poll_by(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest, deadline: Timestamp) -> io::Result<Option<Readiness>> {
        let _ = (s, interest, deadline);
        Err(unsupported())
    }

    /// [`Net::tcp_accept`] after waiting for a connection, or the deadline.
    ///
    /// # Errors
    /// As [`Net::tcp_accept`].
    fn tcp_accept_by(&self, l: &Self::TcpListener, deadline: Timestamp) -> io::Result<Option<(Self::TcpStream, NetAddr)>> {
        wait_for(self, l, Interest::READABLE, deadline, || self.tcp_accept(l))
    }

    /// Connects to `addr`: the stream once connected, the failure as `Err`, and `Ok(None)` at the
    /// deadline, the half-made socket closed. Built from [`Net::tcp_connect_start`],
    /// [`Net::poll_by`], [`Net::poll`] and [`Net::take_error`]: a wait that reaches the deadline
    /// is followed by one last `poll`, so a handshake that ended as the wait did is answered.
    ///
    /// # Errors
    /// `ConnectionRefused`, `TimedOut` for an unanswered handshake, and the errors of the calls it
    /// is built from.
    fn tcp_connect_by(&self, addr: SocketAddr, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<Self::TcpStream>> {
        let stream = self.tcp_connect_start(addr, opts)?;
        if self.poll_by(&stream, Interest::WRITABLE, deadline)?.is_none() && self.poll(&stream, Interest::WRITABLE)?.is_none() {
            return Ok(None);
        }
        match self.take_error(&stream)? {
            Some(e) => Err(e),
            None => Ok(Some(stream)),
        }
    }

    /// [`Net::unix_stream_accept`] after waiting for a connection, or the deadline.
    ///
    /// # Errors
    /// As [`Net::unix_stream_accept`].
    fn unix_stream_accept_by(&self, l: &Self::UnixStreamListener, deadline: Timestamp) -> io::Result<Option<(Self::UnixStream, NetAddr)>> {
        wait_for(self, l, Interest::READABLE, deadline, || self.unix_stream_accept(l))
    }

    /// [`Net::unix_stream_connect`], waiting for room in a full backlog until the deadline. The
    /// default tries once, since a part's calls cannot wait on a listener they do not hold; a
    /// part over the kernel waits in its connect.
    ///
    /// # Errors
    /// As [`Net::unix_stream_connect`].
    fn unix_stream_connect_by(&self, path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<Self::UnixStream>> {
        let _ = deadline;
        self.unix_stream_connect(path, opts)
    }

    /// [`Net::unix_seqpacket_accept`] after waiting for a connection, or the deadline.
    ///
    /// # Errors
    /// As [`Net::unix_seqpacket_accept`].
    fn unix_seqpacket_accept_by(&self, l: &Self::UnixSeqpacketListener, deadline: Timestamp) -> io::Result<Option<(Self::UnixSeqpacket, NetAddr)>> {
        wait_for(self, l, Interest::READABLE, deadline, || self.unix_seqpacket_accept(l))
    }

    /// [`Net::unix_seqpacket_connect`], waiting for room in a full backlog until the deadline, as
    /// [`Net::unix_stream_connect_by`] does.
    ///
    /// # Errors
    /// As [`Net::unix_seqpacket_connect`].
    fn unix_seqpacket_connect_by(&self, path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<Self::UnixSeqpacket>> {
        let _ = deadline;
        self.unix_seqpacket_connect(path, opts)
    }

    /// [`Net::send`] after waiting for room, or the deadline: the count sent, which may be short.
    ///
    /// # Errors
    /// As [`Net::send`].
    fn send_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::WRITABLE, deadline, || self.send(s, buf))
    }

    /// [`Net::recv`] after waiting for bytes, or the deadline.
    ///
    /// # Errors
    /// As [`Net::recv`].
    fn recv_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::READABLE, deadline, || self.recv(s, buf))
    }

    /// [`Net::send_to`] after waiting for room, or the deadline.
    ///
    /// # Errors
    /// As [`Net::send_to`].
    fn send_to_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], to: SocketAddr, deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::WRITABLE, deadline, || self.send_to(s, buf, to))
    }

    /// [`Net::recv_from`] after waiting for a datagram, or the deadline.
    ///
    /// # Errors
    /// As [`Net::recv_from`].
    fn recv_from_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<(usize, NetAddr)>> {
        wait_for(self, s, Interest::READABLE, deadline, || self.recv_from(s, buf))
    }

    /// [`Net::send_msg`] after waiting for room, or the deadline.
    ///
    /// # Errors
    /// As [`Net::send_msg`].
    fn send_msg_by(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &SendMsg<'_>, deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::WRITABLE, deadline, || self.send_msg(s, msg))
    }

    /// [`Net::recv_msg`] after waiting for a message, or the deadline.
    ///
    /// # Errors
    /// As [`Net::recv_msg`].
    fn recv_msg_by(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &mut RecvMsg<'_>, deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::READABLE, deadline, || self.recv_msg(s, msg))
    }

    /// [`Net::send_batch`] after waiting for room, or the deadline.
    ///
    /// # Errors
    /// As [`Net::send_batch`].
    fn send_batch_by(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &[SendMsg<'_>], deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::WRITABLE, deadline, || self.send_batch(s, msgs))
    }

    /// [`Net::recv_batch`] after waiting for a message, or the deadline.
    ///
    /// # Errors
    /// As [`Net::recv_batch`].
    fn recv_batch_by(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &mut [RecvMsg<'_>], deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::READABLE, deadline, || self.recv_batch(s, msgs))
    }

    /// [`Net::send_fds`] after waiting for room, or the deadline.
    ///
    /// # Errors
    /// As [`Net::send_fds`].
    fn send_fds_by(&self, s: &Self::UnixSeqpacket, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::WRITABLE, deadline, || self.send_fds(s, fds, bytes))
    }

    /// [`Net::recv_fds`] after waiting for a message, or the deadline.
    ///
    /// # Errors
    /// As [`Net::recv_fds`].
    fn recv_fds_by(&self, s: &Self::UnixSeqpacket, buf: &mut [u8], max_fds: usize, deadline: Timestamp) -> io::Result<Option<(usize, Vec<Self::ReceivedFd>)>> {
        wait_for(self, s, Interest::READABLE, deadline, || self.recv_fds(s, buf, max_fds))
    }

    /// [`Net::unix_stream_send_fds`] after waiting for room, or the deadline.
    ///
    /// # Errors
    /// As [`Net::unix_stream_send_fds`].
    fn unix_stream_send_fds_by(&self, s: &Self::UnixStream, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::WRITABLE, deadline, || self.unix_stream_send_fds(s, fds, bytes))
    }

    /// [`Net::unix_stream_recv_fds`] after waiting for bytes, or the deadline.
    ///
    /// # Errors
    /// As [`Net::unix_stream_recv_fds`].
    fn unix_stream_recv_fds_by(&self, s: &Self::UnixStream, buf: &mut [u8], fds: &mut Vec<Self::ReceivedFd>, deadline: Timestamp) -> io::Result<Option<usize>> {
        wait_for(self, s, Interest::READABLE, deadline, || self.unix_stream_recv_fds(s, buf, fds))
    }

    /// [`Net::recv_errqueue`] after waiting for a report, or the deadline: a pending report makes
    /// the socket report an error, which every wait reports.
    ///
    /// # Errors
    /// As [`Net::recv_errqueue`].
    fn recv_errqueue_by(&self, s: &(impl AsSocket<Self> + ?Sized), deadline: Timestamp) -> io::Result<Option<TxReport>> {
        wait_for(self, s, Interest::empty(), deadline, || self.recv_errqueue(s))
    }
}

/// Repeats `look` until it answers `Some`, waiting for `s` to be ready for `interest` between
/// looks. The last look is made at the deadline: `Ok(None)` when a look made once `deadline` had
/// passed on the part's clock, read on every pass, finds nothing, and a wait that reaches the
/// deadline is followed by that look.
fn wait_for<N: Net, T>(net: &N, s: &(impl AsSocket<N> + ?Sized), interest: Interest, deadline: Timestamp, mut look: impl FnMut() -> io::Result<Option<T>>) -> io::Result<Option<T>> {
    loop {
        let passed = net.now() >= deadline;
        if let Some(answer) = look()? {
            return Ok(Some(answer));
        }
        if passed {
            return Ok(None);
        }
        if net.poll_by(s, interest, deadline)?.is_none() {
            return look();
        }
    }
}

/// A borrowed descriptor the part checked to be a socket: an inherited or received one, which
/// the socket calls take while it stays where it is.
pub struct SocketView<'a, N: Net> {
    fd: &'a (dyn AsDescriptor<N> + Sync),
    kind: SocketKind,
    domain: SocketDomain,
    _part: PhantomData<fn() -> N>,
}

impl<'a, N: Net> SocketView<'a, N> {
    /// Returns the view of `fd`, of the kind and domain the part read: a world's own `socket_of`
    /// makes it.
    #[must_use]
    pub fn new(fd: &'a (dyn AsDescriptor<N> + Sync), kind: SocketKind, domain: SocketDomain) -> Self {
        Self { fd, kind, domain, _part: PhantomData }
    }

    /// Returns the socket's kind.
    #[must_use]
    pub const fn kind(&self) -> SocketKind {
        self.kind
    }

    /// Returns the socket's domain.
    #[must_use]
    pub const fn domain(&self) -> SocketDomain {
        self.domain
    }
}

impl<N: Net> fmt::Debug for SocketView<'_, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocketView").field("kind", &self.kind).field("domain", &self.domain).finish_non_exhaustive()
    }
}

impl<N: Net> AsDescriptor<N> for SocketView<'_, N> {
    #[inline]
    fn as_descriptor(&self) -> N::Descriptor<'_> {
        self.fd.as_descriptor()
    }
}

impl<N: Net> AsSocket<N> for SocketView<'_, N> {}
