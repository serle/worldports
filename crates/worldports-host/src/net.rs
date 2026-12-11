//! `Host`'s network, `LibcNet`: every socket non-blocking and close-on-exec, each typed call over
//! a `Kernel`, and "nothing yet" answered `Ok(None)`.

mod calls;
mod facts;
mod handles;
mod messages;
mod resolve;

use core::{fmt, ptr, time::Duration};
use std::{
    io,
    net::SocketAddr,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
    vec::Vec,
};

use self::facts::seen;
pub use self::handles::{
    LibcPhc, LibcReceivedFd, LibcReceivedSocket, LibcTcpListener, LibcTcpStream, LibcUdpSocket, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcUnixStream, LibcUnixStreamListener,
};
use crate::{Kernel, LibcFd, LibcOs, Linux, SystemClock, TypedCall, linux::net as raw_net, os::counted};
use worldports::{
    AsDescriptor, AsSocket, Call, Clock, Dcb, EthtoolChannels, EthtoolDrvInfo, EthtoolRingParam, EthtoolTsInfo, FdsTruncated, HandBackError, Interest, Interface, IpFamily, Link, Net, NetAddr,
    NetStats, PhcOffset, PhcTime, RdmaDev, RdmaSys, Readiness, RecvMsg, SendMsg, Shutdown, SockInfo, SockOpt, SocketDomain, SocketKind, SocketView, Timestamp, TxStamp, net_calls,
};

/// [`Host`](struct@crate::Host)'s network: sockets over kernel `K` ([`Linux`] by default), with
/// the world's clock `C`, on which a wait's deadline is read.
///
/// It is the system calls part, [`LibcOs`], seen as the network: its deadlines are read on that
/// part's clock and its kernel calls go through that part's kernel. Every socket is made
/// non-blocking and close-on-exec; every byte call passes `MSG_DONTWAIT`, and every send
/// `MSG_NOSIGNAL`, so a send to a closed peer answers `BrokenPipe` and a borrowed blocking
/// descriptor never waits. The kernel's `EAGAIN` is answered `Ok(None)`. Zero-sized over
/// [`SystemClock`] and [`Linux`].
///
/// ```
/// use std::time::Duration;
///
/// use worldports::{NetAddr, prelude::*};
/// use worldports_host::Host;
///
/// let net = Host.net();
/// let deadline = Host.clock().now() + Duration::from_secs(5);
/// let listener = net.tcp_listen("127.0.0.1:0".parse()?, 16, &[])?;
/// let NetAddr::Ip(addr) = net.local_addr(&listener)? else { unreachable!("a TCP listener has an IP address") };
/// let quotes = net.tcp_connect_by(addr, &[], deadline)?.expect("connected in time");
/// let (desk, _) = net.tcp_accept_by(&listener, deadline)?.expect("accepted in time");
/// net.send_by(&quotes, b"SPX 5912.25", deadline)?;
/// let mut buf = [0u8; 32];
/// let n = net.recv_by(&desk, &mut buf, deadline)?.expect("arrived in time");
/// assert_eq!(&buf[..n], b"SPX 5912.25");
/// assert_eq!(net.recv(&desk, &mut buf)?, None); // nothing yet: never `WouldBlock`
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
pub struct LibcNet<C: Clock = SystemClock, K: Kernel = Linux> {
    os: LibcOs<C, K>,
}

/// [`LibcNet`](struct@LibcNet) over [`SystemClock`] and [`Linux`], as a value: `net: LibcNet`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `net: LibcNet`")]
pub const LibcNet: LibcNet = LibcNet {
    os: LibcOs::with_kernel(SystemClock, Linux),
};

const _: () = assert!(size_of::<LibcNet>() == 0, "`LibcNet` is zero-sized over the system clock and Linux");

/// How long a Unix connect to a full backlog waits before it tries again.
const BACKLOG_RETRY: Duration = Duration::from_millis(1);

impl<C: Clock> LibcNet<C> {
    /// Returns the network on [`Linux`] reading deadlines on `clock`: what `parts!` builds from
    /// the world's clock.
    #[inline]
    #[must_use]
    pub const fn reading(clock: C) -> Self {
        Self { os: LibcOs::reading(clock) }
    }
}

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// Returns the network over `kernel`, reading deadlines on `clock`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(clock: C, kernel: K) -> Self {
        Self {
            os: LibcOs::with_kernel(clock, kernel),
        }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        self.os.kernel()
    }

    /// Lends the system calls part `os` as the network over its clock and kernel, for as long as
    /// it lives.
    #[inline]
    pub(crate) const fn lend(os: &LibcOs<C, K>) -> &Self {
        // SAFETY: `LibcNet<C, K>` is `#[repr(transparent)]` over its one field, a `LibcOs<C, K>`,
        // so a valid, aligned reference to one is a reference to the other, for the same
        // lifetime.
        unsafe { &*ptr::from_ref(os).cast::<Self>() }
    }

    /// Makes typed call `M` (`net.send`): tells the kernel it starts, runs `body`, tells the
    /// kernel how it ended. The detail is written only when the kernel asks.
    #[inline(always)]
    #[track_caller]
    fn typed<M: Call, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::new(M::ENTRY, detail);
        self.kernel().enter(&info)?;
        let answer = body();
        self.kernel().leave(&info, answer.as_ref().map(drop));
        answer
    }

    /// A descriptor this part's kernel made, closed through it.
    #[inline(always)]
    fn fd(&self, fd: OwnedFd) -> LibcFd<K> {
        LibcFd::new(fd, self.kernel().clone())
    }
}

impl<C: Clock, K: Kernel> fmt::Debug for LibcNet<C, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcNet")
    }
}

/// The socket's descriptor, or `EBADF` for a foreign resource.
fn fd_of<C: Clock, K: Kernel>(s: &(impl AsSocket<LibcNet<C, K>> + ?Sized)) -> io::Result<BorrowedFd<'_>> {
    s.as_descriptor().fd()
}

/// "Nothing yet": the kernel's `EAGAIN` as `Ok(None)`.
#[inline]
fn nothing_yet<T>(r: io::Result<T>) -> io::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e),
    }
}

/// The domain of an IP family or address.
const fn ip_domain(v6: bool) -> SocketDomain {
    if v6 { SocketDomain::Inet6 } else { SocketDomain::Inet }
}

impl<C: Clock, K: Kernel> Net for LibcNet<C, K> {
    type TcpStream = LibcTcpStream<K>;
    type TcpListener = LibcTcpListener<K>;
    type UdpSocket = LibcUdpSocket<K>;
    type UnixStream = LibcUnixStream<K>;
    type UnixStreamListener = LibcUnixStreamListener<K>;
    type UnixSeqpacket = LibcUnixSeqpacket<K>;
    type UnixSeqpacketListener = LibcUnixSeqpacketListener<K>;
    type ReceivedFd = LibcReceivedFd<K>;
    type ReceivedSocket = LibcReceivedSocket<K>;
    type Phc = LibcPhc<K>;

    #[track_caller]
    fn resolve_by(&self, host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>> {
        self.typed::<net_calls::ResolveBy, _>(&|f| write!(f, "{host}:{port}"), || self.resolved(host, port, deadline))
    }

    fn stats(&self) -> NetStats {
        NetStats {
            resolve_leaks: raw_net::resolve_leaks(),
        }
    }

    fn now(&self) -> Timestamp {
        self.os.now()
    }

    #[track_caller]
    fn interfaces(&self) -> io::Result<Vec<Interface>> {
        self.typed::<net_calls::Interfaces, _>(&|_| Ok(()), || self.kernel().getifaddrs())
    }

    #[track_caller]
    fn if_nametoindex(&self, ifname: &str) -> io::Result<u32> {
        self.typed::<net_calls::IfNametoindex, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().if_nametoindex(ifname)))
    }

    #[track_caller]
    fn rtnl_getlink(&self, ifname: &str) -> io::Result<Link> {
        self.typed::<net_calls::RtnlGetlink, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().rtnl_getlink(ifname)))
    }

    #[track_caller]
    fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<EthtoolDrvInfo> {
        self.typed::<net_calls::EthtoolDrvinfo, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_drvinfo(ifname)))
    }

    #[track_caller]
    fn ethtool_channels(&self, ifname: &str) -> io::Result<EthtoolChannels> {
        self.typed::<net_calls::EthtoolChannels, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_channels(ifname)))
    }

    #[track_caller]
    fn ethtool_ringparam(&self, ifname: &str) -> io::Result<EthtoolRingParam> {
        self.typed::<net_calls::EthtoolRingparam, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_ringparam(ifname)))
    }

    #[track_caller]
    fn ethtool_ts_info(&self, ifname: &str) -> io::Result<EthtoolTsInfo> {
        self.typed::<net_calls::EthtoolTsInfo, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_ts_info(ifname)))
    }

    #[track_caller]
    fn rdma_sys_get(&self) -> io::Result<RdmaSys> {
        self.typed::<net_calls::RdmaSysGet, _>(&|_| Ok(()), || seen(self.kernel().rdma_sys_get()))
    }

    #[track_caller]
    fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev> {
        self.typed::<net_calls::RdmaDevGet, _>(&|f| write!(f, "{rdma_dev}"), || seen(self.kernel().rdma_dev_get(rdma_dev)))
    }

    #[track_caller]
    fn dcb_get(&self, ifname: &str) -> io::Result<Dcb> {
        self.typed::<net_calls::DcbGet, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().dcb_get(ifname)))
    }

    #[track_caller]
    fn phc_open(&self, ifname: &str) -> io::Result<LibcPhc<K>> {
        self.typed::<net_calls::PhcOpen, _>(&|f| write!(f, "{ifname}"), || self.phc_opened(ifname))
    }

    #[track_caller]
    fn phc_gettime(&self, phc: &LibcPhc<K>) -> io::Result<PhcTime> {
        self.typed::<net_calls::PhcGettime, _>(&|f| write!(f, "{phc:?}"), || self.kernel().phc_gettime(phc.as_fd()))
    }

    #[track_caller]
    fn phc_offset(&self, phc: &LibcPhc<K>, samples: u8) -> io::Result<PhcOffset> {
        self.typed::<net_calls::PhcOffset, _>(&|f| write!(f, "{phc:?} {samples}"), || {
            // SAFETY: only `phc_open` makes a `LibcPhc`, and its descriptor names a PTP hardware
            // clock (the `Kernel`'s **A clock** promise).
            unsafe { self.kernel().phc_offset(phc.as_fd(), samples) }
        })
    }

    #[track_caller]
    fn tcp_socket(&self, family: IpFamily, opts: &[SockOpt]) -> io::Result<LibcTcpStream<K>> {
        self.typed::<net_calls::TcpSocket, _>(&|f| write!(f, "{family:?} {opts:?}"), || {
            self.made(ip_domain(family == IpFamily::V6), SocketKind::Stream, opts, |_| Ok(())).map(LibcTcpStream)
        })
    }

    #[track_caller]
    fn tcp_listen(&self, addr: SocketAddr, backlog: u32, opts: &[SockOpt]) -> io::Result<LibcTcpListener<K>> {
        self.typed::<net_calls::TcpListen, _>(&|f| write!(f, "{addr} {backlog} {opts:?}"), || {
            self.listening(ip_domain(addr.is_ipv6()), SocketKind::Stream, &NetAddr::Ip(addr), backlog, opts).map(LibcTcpListener)
        })
    }

    #[track_caller]
    fn tcp_accept(&self, l: &LibcTcpListener<K>) -> io::Result<Option<(LibcTcpStream<K>, NetAddr)>> {
        self.typed::<net_calls::TcpAccept, _>(&|f| write!(f, "{l:?}"), || Ok(self.accepted(l.as_fd())?.map(|(s, a)| (LibcTcpStream(s), a))))
    }

    #[track_caller]
    fn tcp_connect_start(&self, addr: SocketAddr, opts: &[SockOpt]) -> io::Result<LibcTcpStream<K>> {
        self.typed::<net_calls::TcpConnectStart, _>(&|f| write!(f, "{addr} {opts:?}"), || {
            self.made(ip_domain(addr.is_ipv6()), SocketKind::Stream, opts, |fd| match self.kernel().connect(fd, &NetAddr::Ip(addr)) {
                Err(e) if e.raw_os_error() == Some(libc::EINPROGRESS) => Ok(()),
                other => other,
            })
            .map(LibcTcpStream)
        })
    }

    #[track_caller]
    fn udp_bind(&self, addr: SocketAddr, opts: &[SockOpt]) -> io::Result<LibcUdpSocket<K>> {
        self.typed::<net_calls::UdpBind, _>(&|f| write!(f, "{addr} {opts:?}"), || {
            self.made(ip_domain(addr.is_ipv6()), SocketKind::Datagram, opts, |fd| self.kernel().bind(fd, &NetAddr::Ip(addr)))
                .map(LibcUdpSocket)
        })
    }

    #[track_caller]
    fn udp_connect(&self, s: &LibcUdpSocket<K>, peer: SocketAddr) -> io::Result<()> {
        self.typed::<net_calls::UdpConnect, _>(&|f| write!(f, "{s:?} {peer}"), || self.kernel().connect(s.as_fd(), &NetAddr::Ip(peer)))
    }

    #[track_caller]
    fn unix_stream_listen(&self, path: &Path, backlog: u32, opts: &[SockOpt]) -> io::Result<LibcUnixStreamListener<K>> {
        self.typed::<net_calls::UnixStreamListen, _>(&|f| write!(f, "{} {backlog} {opts:?}", path.display()), || {
            self.listening(SocketDomain::Unix, SocketKind::Stream, &NetAddr::Unix(path.to_path_buf()), backlog, opts)
                .map(LibcUnixStreamListener)
        })
    }

    #[track_caller]
    fn unix_stream_accept(&self, l: &LibcUnixStreamListener<K>) -> io::Result<Option<(LibcUnixStream<K>, NetAddr)>> {
        self.typed::<net_calls::UnixStreamAccept, _>(&|f| write!(f, "{l:?}"), || Ok(self.accepted(l.as_fd())?.map(|(s, a)| (LibcUnixStream(s), a))))
    }

    #[track_caller]
    fn unix_stream_connect(&self, path: &Path, opts: &[SockOpt]) -> io::Result<Option<LibcUnixStream<K>>> {
        self.typed::<net_calls::UnixStreamConnect, _>(&|f| write!(f, "{} {opts:?}", path.display()), || {
            Ok(self.unix_connected(SocketKind::Stream, path, opts)?.map(LibcUnixStream))
        })
    }

    fn unix_stream_connect_by(&self, path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<LibcUnixStream<K>>> {
        self.retried(deadline, || self.unix_stream_connect(path, opts))
    }

    #[track_caller]
    fn unix_stream_pair(&self) -> io::Result<(LibcUnixStream<K>, LibcUnixStream<K>)> {
        self.typed::<net_calls::UnixStreamPair, _>(&|f| f.write_str(""), || {
            let (a, b) = self.kernel().socketpair(SocketKind::Stream)?;
            Ok((LibcUnixStream(self.fd(a)), LibcUnixStream(self.fd(b))))
        })
    }

    #[track_caller]
    fn unix_seqpacket_listen(&self, path: &Path, backlog: u32, opts: &[SockOpt]) -> io::Result<LibcUnixSeqpacketListener<K>> {
        self.typed::<net_calls::UnixSeqpacketListen, _>(&|f| write!(f, "{} {backlog} {opts:?}", path.display()), || {
            self.listening(SocketDomain::Unix, SocketKind::Seqpacket, &NetAddr::Unix(path.to_path_buf()), backlog, opts)
                .map(LibcUnixSeqpacketListener)
        })
    }

    #[track_caller]
    fn unix_seqpacket_accept(&self, l: &LibcUnixSeqpacketListener<K>) -> io::Result<Option<(LibcUnixSeqpacket<K>, NetAddr)>> {
        self.typed::<net_calls::UnixSeqpacketAccept, _>(&|f| write!(f, "{l:?}"), || Ok(self.accepted(l.as_fd())?.map(|(s, a)| (LibcUnixSeqpacket(s), a))))
    }

    #[track_caller]
    fn unix_seqpacket_connect(&self, path: &Path, opts: &[SockOpt]) -> io::Result<Option<LibcUnixSeqpacket<K>>> {
        self.typed::<net_calls::UnixSeqpacketConnect, _>(&|f| write!(f, "{} {opts:?}", path.display()), || {
            Ok(self.unix_connected(SocketKind::Seqpacket, path, opts)?.map(LibcUnixSeqpacket))
        })
    }

    fn unix_seqpacket_connect_by(&self, path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<LibcUnixSeqpacket<K>>> {
        self.retried(deadline, || self.unix_seqpacket_connect(path, opts))
    }

    #[track_caller]
    fn unix_seqpacket_pair(&self) -> io::Result<(LibcUnixSeqpacket<K>, LibcUnixSeqpacket<K>)> {
        self.typed::<net_calls::UnixSeqpacketPair, _>(&|f| f.write_str(""), || {
            let (a, b) = self.kernel().socketpair(SocketKind::Seqpacket)?;
            Ok((LibcUnixSeqpacket(self.fd(a)), LibcUnixSeqpacket(self.fd(b))))
        })
    }

    #[track_caller]
    fn send(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8]) -> io::Result<Option<usize>> {
        self.typed::<net_calls::Send, _>(&|f| write!(f, "{} {} bytes", s.as_descriptor(), buf.len()), || self.sent(fd_of(s)?, buf, None))
    }

    #[track_caller]
    fn recv(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8]) -> io::Result<Option<usize>> {
        let room = buf.len();
        self.typed::<net_calls::Recv, _>(&|f| write!(f, "{} {room} bytes", s.as_descriptor()), || Ok(self.received(fd_of(s)?, buf)?.map(|(n, _)| n)))
    }

    #[track_caller]
    fn send_to(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], to: SocketAddr) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendTo, _>(&|f| write!(f, "{} {} bytes to {to}", s.as_descriptor(), buf.len()), || self.sent(fd_of(s)?, buf, Some(to)))
    }

    #[track_caller]
    fn recv_from(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8]) -> io::Result<Option<(usize, NetAddr)>> {
        let room = buf.len();
        self.typed::<net_calls::RecvFrom, _>(&|f| write!(f, "{} {room} bytes", s.as_descriptor()), || self.received(fd_of(s)?, buf))
    }

    #[track_caller]
    fn send_msg(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &SendMsg<'_>) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendMsg, _>(&|f| write!(f, "{} {} bytes {:?}", s.as_descriptor(), msg.bytes.len(), msg.meta), || self.message_sent(fd_of(s)?, msg))
    }

    #[track_caller]
    fn recv_msg(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &mut RecvMsg<'_>) -> io::Result<Option<usize>> {
        let room = msg.buf.len();
        self.typed::<net_calls::RecvMsg, _>(&|f| write!(f, "{} {room} bytes", s.as_descriptor()), || self.message_received(fd_of(s)?, msg))
    }

    #[track_caller]
    fn send_batch(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &[SendMsg<'_>]) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendBatch, _>(&|f| write!(f, "{} {} messages", s.as_descriptor(), msgs.len()), || self.batch_sent(fd_of(s)?, msgs))
    }

    #[track_caller]
    fn recv_batch(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &mut [RecvMsg<'_>]) -> io::Result<Option<usize>> {
        let n = msgs.len();
        self.typed::<net_calls::RecvBatch, _>(&|f| write!(f, "{} {n} messages", s.as_descriptor()), || self.batch_received(fd_of(s)?, msgs))
    }

    #[track_caller]
    fn recv_errqueue(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<TxStamp>> {
        self.typed::<net_calls::RecvErrqueue, _>(&|f| write!(f, "{}", s.as_descriptor()), || nothing_yet(self.kernel().recv_errqueue(fd_of(s)?)))
    }

    #[track_caller]
    fn send_fds(&self, s: &LibcUnixSeqpacket<K>, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendFds, _>(&|f| write!(f, "{s:?} {} fds {} bytes", fds.len(), bytes.len()), || {
            let fds = fds.iter().map(|r| r.as_descriptor().fd()).collect::<io::Result<Vec<_>>>()?;
            Ok(nothing_yet(self.kernel().send_fds(s.as_fd(), &fds, bytes))?.map(|n| counted("send_fds", n, bytes.len())))
        })
    }

    #[track_caller]
    fn recv_fds(&self, s: &LibcUnixSeqpacket<K>, buf: &mut [u8], max_fds: usize) -> io::Result<Option<(usize, Vec<LibcReceivedFd<K>>)>> {
        let room = buf.len();
        self.typed::<net_calls::RecvFds, _>(&|f| write!(f, "{s:?} {room} bytes {max_fds} fds"), || {
            let answer = self.kernel().recv_fds(s.as_fd(), buf, max_fds).map_err(|e| self.truncated(e));
            let Some((n, fds)) = nothing_yet(answer)? else { return Ok(None) };
            counted("recv_fds", fds.len(), max_fds);
            let fds = fds.into_iter().map(|fd| LibcReceivedFd(self.fd(fd))).collect();
            Ok(Some((counted("recv_fds", n, room), fds)))
        })
    }

    #[track_caller]
    fn received_socket(&self, fd: LibcReceivedFd<K>) -> Result<LibcReceivedSocket<K>, HandBackError<LibcReceivedFd<K>>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{fd:?}");
        let info = TypedCall::new(<net_calls::ReceivedSocket as Call>::ENTRY, &detail);
        if let Err(error) = self.kernel().enter(&info) {
            return Err(HandBackError { error, value: fd });
        }
        let kind = self.kind_of(fd.as_fd());
        self.kernel().leave(&info, kind.as_ref().map(drop));
        match kind {
            Ok(Some(_)) => Ok(LibcReceivedSocket(fd.0)),
            Ok(None) => Err(HandBackError {
                error: io::Error::new(io::ErrorKind::InvalidInput, "the received descriptor is not a socket"),
                value: fd,
            }),
            Err(error) => Err(HandBackError { error, value: fd }),
        }
    }

    #[track_caller]
    fn socket_of<'a>(&self, fd: &'a (dyn AsDescriptor<Self> + Sync)) -> io::Result<Option<SocketView<'a, Self>>> {
        self.typed::<net_calls::SocketOf, _>(&|f| write!(f, "{}", fd.as_descriptor()), || {
            let raw = fd.as_descriptor().fd()?;
            let Some(kind) = self.kind_of(raw)? else { return Ok(None) };
            Ok(Some(SocketView::new(fd, kind, self.domain_of(raw)?)))
        })
    }

    #[track_caller]
    fn setsockopt(&self, s: &(impl AsSocket<Self> + ?Sized), opt: SockOpt) -> io::Result<()> {
        self.typed::<net_calls::Setsockopt, _>(&|f| write!(f, "{} {opt:?}", s.as_descriptor()), || self.kernel().setsockopt(fd_of(s)?, opt))
    }

    #[track_caller]
    fn sock_info(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<SockInfo> {
        self.typed::<net_calls::SockInfo, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.info_of(fd_of(s)?))
    }

    #[track_caller]
    fn local_addr(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<NetAddr> {
        self.typed::<net_calls::LocalAddr, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.kernel().getsockname(fd_of(s)?))
    }

    #[track_caller]
    fn peer_addr(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<NetAddr> {
        self.typed::<net_calls::PeerAddr, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.kernel().getpeername(fd_of(s)?))
    }

    #[track_caller]
    fn take_error(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<io::Error>> {
        self.typed::<net_calls::TakeError, _>(&|f| write!(f, "{}", s.as_descriptor()), || {
            let e = self.int_opt(fd_of(s)?, libc::SOL_SOCKET, libc::SO_ERROR)?;
            Ok((e != 0).then(|| io::Error::from_raw_os_error(e)))
        })
    }

    #[track_caller]
    fn shutdown(&self, s: &(impl AsSocket<Self> + ?Sized), how: Shutdown) -> io::Result<()> {
        self.typed::<net_calls::Shutdown, _>(&|f| write!(f, "{} {how:?}", s.as_descriptor()), || self.kernel().shutdown(fd_of(s)?, how))
    }

    fn poll(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest) -> io::Result<Option<Readiness>> {
        self.os.poll_one(fd_of(s)?, interest, None)
    }

    fn poll_by(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest, deadline: Timestamp) -> io::Result<Option<Readiness>> {
        self.os.poll_one(fd_of(s)?, interest, Some(deadline))
    }
}

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// The kernel's error, with a cut message's descriptors (`FdsTruncated<OwnedFd>`) made this
    /// part's own (`FdsTruncated<LibcReceivedFd<K>>`), so the caller's downcast by its world
    /// finds them.
    #[cold]
    fn truncated(&self, e: io::Error) -> io::Error {
        FdsTruncated::rewrap(e, |fd: OwnedFd| LibcReceivedFd(self.fd(fd)))
    }

    /// Repeats a Unix connect that found the listener's backlog full, pausing between tries,
    /// until it connects or `deadline`: `None` only when a try made once `deadline` had passed
    /// found the backlog still full.
    fn retried<T>(&self, deadline: Timestamp, mut connect: impl FnMut() -> io::Result<Option<T>>) -> io::Result<Option<T>> {
        loop {
            let passed = self.os.passed(deadline);
            if let Some(s) = connect()? {
                return Ok(Some(s));
            }
            if passed {
                return Ok(None);
            }
            self.os.pause(deadline, BACKLOG_RETRY)?;
        }
    }
}
