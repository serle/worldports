//! `Host`'s network, `LibcNet`: every socket non-blocking and close-on-exec, each typed call over
//! a `Kernel`, and "nothing yet" answered `Ok(None)`.

mod calls;
mod facts;
mod handles;
mod messages;
mod resolve;
mod xdp;

use core::{
    fmt,
    ops::Range,
    ptr::{self, NonNull},
};
use std::{
    io,
    net::SocketAddr,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
    vec::Vec,
};

use self::facts::{fact_impls, seen};
pub use self::handles::{
    LibcPhc, LibcReceivedFd, LibcReceivedSocket, LibcTcpListener, LibcTcpStream, LibcUdpSocket, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcUnixStream, LibcUnixStreamListener,
};
pub use self::resolve::LibcLookup;
pub use self::xdp::{LibcXdpRx, LibcXdpTx, LibcXdpUmem};
use crate::{
    Kernel, LibcFd, LibcOs, Linux, SystemClock, TypedCall,
    kernel::{Entered, sure},
    linux::net as raw_net,
};
use worldports::{
    AsDescriptor, AsSocket, Clock, Dcb, DevlinkHandle, DevlinkInfo, DevlinkPort, DevmemBinding, DevmemFragment, DevmemTokens, DmaBuf, EswitchMode, EthtoolChannels, EthtoolDrvInfo, EthtoolFeature,
    EthtoolRingSizes, EthtoolRings, EthtoolTsInfo, HandBackError, Interest, Interface, IpFamily, Link, Mapped, Net, NetAddr, NetStats, NetdevQueue, PeerCredentials, PhcOffset, PhcTime, QueueBindings,
    QueueType, RdmaDev, RdmaSys, Readiness, RecvMsg, SendMsg, Shutdown, SockInfo, SockOpt, SocketDomain, SocketKind, SocketView, SystemCall, Timestamp, TxReport, XdpBind, XdpCaps, XdpOptions,
    XdpStatistics, XdpUmemConfig, net_calls,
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
    fn typed<M: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::system::<M>(detail);
        self.kernel().enter(&info)?;
        let entered = Entered::new(self.kernel(), &info);
        let answer = body();
        entered.leave(answer.as_ref().map(drop));
        answer
    }

    /// Makes typed call `M`, a `_by` form, as one call: `look` at the socket, repeated until it
    /// answers `Some`, with a wait until `s` is ready for `events` between two looks. The last
    /// look is made once `deadline` has passed.
    #[inline(always)]
    #[track_caller]
    fn waited<M: SystemCall, T>(
        &self,
        s: &(impl AsSocket<Self> + ?Sized),
        events: i16,
        deadline: Timestamp,
        detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result,
        mut look: impl FnMut(BorrowedFd<'_>) -> io::Result<Option<T>>,
    ) -> io::Result<Option<T>> {
        self.typed::<M, _>(&|f| write!(f, "{} by {deadline}", fmt::from_fn(detail)), || {
            let fd = fd_of(s)?;
            self.os.look_until(fd, events, deadline, || look(fd))
        })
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

/// `poll(2)`'s events for something to receive or accept, the peer's shutdown included.
const ARRIVED: i16 = libc::POLLIN | libc::POLLRDHUP;

/// `poll(2)`'s events for room to send.
const ROOM: i16 = libc::POLLOUT;

/// The socket's descriptor, or `EBADF` for a foreign resource.
fn fd_of<C: Clock, K: Kernel>(s: &(impl AsSocket<LibcNet<C, K>> + ?Sized)) -> io::Result<BorrowedFd<'_>> {
    s.as_descriptor().fd()
}

/// The descriptors of `fds`, or `EBADF` for a foreign one.
fn raw_fds<'a, C: Clock, K: Kernel>(fds: &'a [&'a (dyn AsDescriptor<LibcNet<C, K>> + Sync)]) -> io::Result<Vec<BorrowedFd<'a>>> {
    fds.iter().map(|r| r.as_descriptor().fd()).collect()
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
    type Lookup = LibcLookup<K>;
    type XdpUmem = LibcXdpUmem<K>;
    type XdpRx = LibcXdpRx<K>;
    type XdpTx = LibcXdpTx<K>;

    #[track_caller]
    fn resolve_by(&self, host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>> {
        self.typed::<net_calls::ResolveBy, _>(&|f| write!(f, "{host}:{port}"), || self.resolved(host, port, deadline))
    }

    #[track_caller]
    fn resolve_start(&self, host: &str, port: u16) -> io::Result<LibcLookup<K>> {
        self.typed::<net_calls::ResolveStart, _>(&|f| write!(f, "{host}:{port}"), || self.resolve_started(host, port))
    }

    #[track_caller]
    fn resolve(&self, lookup: &LibcLookup<K>) -> io::Result<Option<Vec<SocketAddr>>> {
        self.typed::<net_calls::Resolve, _>(&|f| write!(f, "{lookup:?}"), || lookup.answered())
    }

    #[track_caller]
    fn stats(&self) -> NetStats {
        sure::<K, net_calls::Stats, _>(self.kernel(), &|_| Ok(()), || NetStats {
            resolve_leaks: raw_net::resolve_leaks(),
        })
    }

    fn now(&self) -> Timestamp {
        self.os.now()
    }

    fact_impls!();

    #[track_caller]
    fn xdp_umem(&self, cfg: &XdpUmemConfig) -> io::Result<LibcXdpUmem<K>> {
        self.typed::<net_calls::XdpUmem, _>(&|f| write!(f, "{} x {} +{} {:?}", cfg.chunks, cfg.chunk_size.bytes(), cfg.headroom, cfg.pages), || {
            self.xdp_umem_made(cfg)
        })
    }

    #[track_caller]
    fn xdp_umem_over<M: Mapped + 'static>(&self, map: M, offset: usize, cfg: &XdpUmemConfig) -> Result<LibcXdpUmem<K>, HandBackError<M>> {
        let (at, len) = (map.as_ptr(), map.len());
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{at:p}+{len:#x} at {offset:#x}: {} x {} +{}", cfg.chunks, cfg.chunk_size.bytes(), cfg.headroom);
        let info = TypedCall::system::<net_calls::XdpUmemOver>(&detail);
        if let Err(error) = self.kernel().enter(&info) {
            return Err(HandBackError { error, value: map });
        }
        let entered = Entered::new(self.kernel(), &info);
        let answer = self.xdp_umem_over_made(map, offset, cfg);
        entered.leave(answer.as_ref().map(drop).map_err(|refused| &refused.error));
        answer
    }

    #[track_caller]
    unsafe fn xdp_umem_over_raw(&self, memory: NonNull<u8>, cfg: &XdpUmemConfig) -> io::Result<LibcXdpUmem<K>> {
        self.typed::<net_calls::XdpUmemOverRaw, _>(&|f| write!(f, "{memory:p}: {} x {} +{}", cfg.chunks, cfg.chunk_size.bytes(), cfg.headroom), || {
            // SAFETY: the caller's contract (`Net::xdp_umem_over_raw`'s `# Safety`), passed on.
            unsafe { self.xdp_umem_over_raw_made(memory, cfg) }
        })
    }

    #[track_caller]
    fn xdp_bind(&self, umem: &LibcXdpUmem<K>, bind: &XdpBind) -> io::Result<(LibcXdpRx<K>, LibcXdpTx<K>)> {
        self.typed::<net_calls::XdpBind, _>(&|f| write!(f, "{umem:?} {bind:?}"), || self.xdp_bound(umem, bind))
    }

    #[inline]
    #[track_caller]
    fn xdp_kick_tx(&self, tx: &LibcXdpTx<K>) -> io::Result<Option<()>> {
        self.typed::<net_calls::XdpKickTx, _>(&|f| write!(f, "{tx:?}"), || self.xdp_kicked_tx(tx))
    }

    #[inline]
    #[track_caller]
    fn xdp_kick_rx(&self, rx: &LibcXdpRx<K>) -> io::Result<Option<()>> {
        self.typed::<net_calls::XdpKickRx, _>(&|f| write!(f, "{rx:?}"), || self.xdp_kicked_rx(rx))
    }

    #[track_caller]
    fn xdp_statistics(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<XdpStatistics> {
        self.typed::<net_calls::XdpStatistics, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.xdp_statistics_of(fd_of(s)?))
    }

    #[track_caller]
    fn xdp_options(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<XdpOptions> {
        self.typed::<net_calls::XdpOptions, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.xdp_options_of(fd_of(s)?))
    }

    #[track_caller]
    unsafe fn devmem_bind_rx<F: AsDescriptor<Self>, L>(&self, ifindex: u32, queues: &[u32], buf: &DmaBuf<F, L>) -> io::Result<DevmemBinding<LibcReceivedFd<K>>> {
        let fd = buf.as_descriptor();
        self.typed::<net_calls::DevmemBindRx, _>(&|f| write!(f, "{ifindex} {queues:?} {fd}"), || {
            // SAFETY: the caller's contract (`Net::devmem_bind_rx`'s `# Safety`), passed on.
            self.devmem_bound(unsafe { self.kernel().devmem_bind_rx(ifindex, queues, fd.fd()?) })
        })
    }

    #[track_caller]
    fn devmem_bind_tx<F: AsDescriptor<Self>, L>(&self, ifindex: u32, buf: &DmaBuf<F, L>) -> io::Result<DevmemBinding<LibcReceivedFd<K>>> {
        let fd = buf.as_descriptor();
        self.typed::<net_calls::DevmemBindTx, _>(&|f| write!(f, "{ifindex} {fd}"), || self.devmem_bound(self.kernel().devmem_bind_tx(ifindex, fd.fd()?)))
    }

    #[track_caller]
    unsafe fn send_devmem(&self, s: &LibcTcpStream<K>, binding: &DevmemBinding<LibcReceivedFd<K>>, range: Range<u64>) -> io::Result<Option<usize>> {
        let (id, detail) = (binding.id(), range.clone());
        self.typed::<net_calls::SendDevmem, _>(&|f| write!(f, "{} binding {id} {detail:?}", AsDescriptor::<Self>::as_descriptor(s)), || {
            // SAFETY: the caller's contract (`Net::send_devmem`'s `# Safety`), passed on.
            nothing_yet(unsafe { self.kernel().send_devmem(fd_of::<C, K>(s)?, id, range.clone()) })
        })
    }

    #[track_caller]
    fn recv_devmem(&self, s: &LibcTcpStream<K>, buf: &mut [u8], fragments: &mut Vec<DevmemFragment>) -> io::Result<Option<usize>> {
        let room = buf.len();
        self.typed::<net_calls::RecvDevmem, _>(&|f| write!(f, "{} {room} bytes", AsDescriptor::<Self>::as_descriptor(s)), || {
            nothing_yet(self.kernel().recv_devmem(fd_of::<C, K>(s)?, buf, fragments))
        })
    }

    #[track_caller]
    unsafe fn devmem_dontneed(&self, s: &LibcTcpStream<K>, tokens: &[DevmemTokens]) -> io::Result<usize> {
        self.typed::<net_calls::DevmemDontneed, _>(&|f| write!(f, "{} {} runs", AsDescriptor::<Self>::as_descriptor(s), tokens.len()), || {
            // SAFETY: the caller's contract (`Net::devmem_dontneed`'s `# Safety`), passed on.
            unsafe { self.kernel().devmem_dontneed(fd_of::<C, K>(s)?, tokens) }
        })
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
    fn tcp_accept_by(&self, l: &LibcTcpListener<K>, deadline: Timestamp) -> io::Result<Option<(LibcTcpStream<K>, NetAddr)>> {
        self.waited::<net_calls::TcpAcceptBy, _>(l, ARRIVED, deadline, &|f| write!(f, "{l:?}"), |fd| Ok(self.accepted(fd)?.map(|(s, a)| (LibcTcpStream(s), a))))
    }

    #[track_caller]
    fn tcp_connect_start(&self, addr: SocketAddr, opts: &[SockOpt]) -> io::Result<LibcTcpStream<K>> {
        self.typed::<net_calls::TcpConnectStart, _>(&|f| write!(f, "{addr} {opts:?}"), || self.connecting(addr, opts).map(LibcTcpStream))
    }

    #[track_caller]
    fn tcp_connect_by(&self, addr: SocketAddr, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<LibcTcpStream<K>>> {
        self.typed::<net_calls::TcpConnectBy, _>(&|f| write!(f, "{addr} {opts:?} by {deadline}"), || Ok(self.connected(addr, opts, deadline)?.map(LibcTcpStream)))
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
    fn unix_stream_accept_by(&self, l: &LibcUnixStreamListener<K>, deadline: Timestamp) -> io::Result<Option<(LibcUnixStream<K>, NetAddr)>> {
        self.waited::<net_calls::UnixStreamAcceptBy, _>(l, ARRIVED, deadline, &|f| write!(f, "{l:?}"), |fd| Ok(self.accepted(fd)?.map(|(s, a)| (LibcUnixStream(s), a))))
    }

    #[track_caller]
    fn unix_stream_connect(&self, path: &Path, opts: &[SockOpt]) -> io::Result<Option<LibcUnixStream<K>>> {
        self.typed::<net_calls::UnixStreamConnect, _>(&|f| write!(f, "{} {opts:?}", path.display()), || {
            Ok(self.unix_connected(SocketKind::Stream, path, opts)?.map(LibcUnixStream))
        })
    }

    #[track_caller]
    fn unix_stream_connect_by(&self, path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<LibcUnixStream<K>>> {
        self.typed::<net_calls::UnixStreamConnectBy, _>(&|f| write!(f, "{} {opts:?} by {deadline}", path.display()), || {
            Ok(self.retried(deadline, || self.unix_connected(SocketKind::Stream, path, opts))?.map(LibcUnixStream))
        })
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
    fn unix_seqpacket_accept_by(&self, l: &LibcUnixSeqpacketListener<K>, deadline: Timestamp) -> io::Result<Option<(LibcUnixSeqpacket<K>, NetAddr)>> {
        self.waited::<net_calls::UnixSeqpacketAcceptBy, _>(l, ARRIVED, deadline, &|f| write!(f, "{l:?}"), |fd| Ok(self.accepted(fd)?.map(|(s, a)| (LibcUnixSeqpacket(s), a))))
    }

    #[track_caller]
    fn unix_seqpacket_connect(&self, path: &Path, opts: &[SockOpt]) -> io::Result<Option<LibcUnixSeqpacket<K>>> {
        self.typed::<net_calls::UnixSeqpacketConnect, _>(&|f| write!(f, "{} {opts:?}", path.display()), || {
            Ok(self.unix_connected(SocketKind::Seqpacket, path, opts)?.map(LibcUnixSeqpacket))
        })
    }

    #[track_caller]
    fn unix_seqpacket_connect_by(&self, path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<LibcUnixSeqpacket<K>>> {
        self.typed::<net_calls::UnixSeqpacketConnectBy, _>(&|f| write!(f, "{} {opts:?} by {deadline}", path.display()), || {
            Ok(self.retried(deadline, || self.unix_connected(SocketKind::Seqpacket, path, opts))?.map(LibcUnixSeqpacket))
        })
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
    fn send_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {} bytes", s.as_descriptor(), buf.len());
        self.waited::<net_calls::SendBy, _>(s, ROOM, deadline, &detail, |fd| self.sent(fd, buf, None))
    }

    #[track_caller]
    fn recv(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8]) -> io::Result<Option<usize>> {
        let room = buf.len();
        self.typed::<net_calls::Recv, _>(&|f| write!(f, "{} {room} bytes", s.as_descriptor()), || self.read(fd_of(s)?, buf))
    }

    #[track_caller]
    fn recv_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        let room = buf.len();
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {room} bytes", s.as_descriptor());
        self.waited::<net_calls::RecvBy, _>(s, ARRIVED, deadline, &detail, |fd| self.read(fd, buf))
    }

    #[track_caller]
    fn send_to(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], to: SocketAddr) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendTo, _>(&|f| write!(f, "{} {} bytes to {to}", s.as_descriptor(), buf.len()), || self.sent(fd_of(s)?, buf, Some(to)))
    }

    #[track_caller]
    fn send_to_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &[u8], to: SocketAddr, deadline: Timestamp) -> io::Result<Option<usize>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {} bytes to {to}", s.as_descriptor(), buf.len());
        self.waited::<net_calls::SendToBy, _>(s, ROOM, deadline, &detail, |fd| self.sent(fd, buf, Some(to)))
    }

    #[track_caller]
    fn recv_from(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8]) -> io::Result<Option<(usize, NetAddr)>> {
        let room = buf.len();
        self.typed::<net_calls::RecvFrom, _>(&|f| write!(f, "{} {room} bytes", s.as_descriptor()), || self.received(fd_of(s)?, buf))
    }

    #[track_caller]
    fn recv_from_by(&self, s: &(impl AsSocket<Self> + ?Sized), buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<(usize, NetAddr)>> {
        let room = buf.len();
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {room} bytes", s.as_descriptor());
        self.waited::<net_calls::RecvFromBy, _>(s, ARRIVED, deadline, &detail, |fd| self.received(fd, buf))
    }

    #[track_caller]
    fn send_msg(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &SendMsg<'_>) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendMsg, _>(&|f| write!(f, "{} {} bytes {:?}", s.as_descriptor(), msg.bytes.len(), msg.meta), || self.message_sent(fd_of(s)?, msg))
    }

    #[track_caller]
    fn send_msg_by(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &SendMsg<'_>, deadline: Timestamp) -> io::Result<Option<usize>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {} bytes {:?}", s.as_descriptor(), msg.bytes.len(), msg.meta);
        self.waited::<net_calls::SendMsgBy, _>(s, ROOM, deadline, &detail, |fd| self.message_sent(fd, msg))
    }

    #[track_caller]
    fn recv_msg(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &mut RecvMsg<'_>) -> io::Result<Option<usize>> {
        let room = msg.buf.len();
        self.typed::<net_calls::RecvMsg, _>(&|f| write!(f, "{} {room} bytes", s.as_descriptor()), || self.message_received(fd_of(s)?, msg))
    }

    #[track_caller]
    fn recv_msg_by(&self, s: &(impl AsSocket<Self> + ?Sized), msg: &mut RecvMsg<'_>, deadline: Timestamp) -> io::Result<Option<usize>> {
        let room = msg.buf.len();
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {room} bytes", s.as_descriptor());
        self.waited::<net_calls::RecvMsgBy, _>(s, ARRIVED, deadline, &detail, |fd| self.message_received(fd, msg))
    }

    #[track_caller]
    fn send_batch(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &[SendMsg<'_>]) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendBatch, _>(&|f| write!(f, "{} {} messages", s.as_descriptor(), msgs.len()), || self.batch_sent(fd_of(s)?, msgs))
    }

    #[track_caller]
    fn send_batch_by(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &[SendMsg<'_>], deadline: Timestamp) -> io::Result<Option<usize>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {} messages", s.as_descriptor(), msgs.len());
        self.waited::<net_calls::SendBatchBy, _>(s, ROOM, deadline, &detail, |fd| self.batch_sent(fd, msgs))
    }

    #[track_caller]
    fn recv_batch(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &mut [RecvMsg<'_>]) -> io::Result<Option<usize>> {
        let n = msgs.len();
        self.typed::<net_calls::RecvBatch, _>(&|f| write!(f, "{} {n} messages", s.as_descriptor()), || self.batch_received(fd_of(s)?, msgs))
    }

    #[track_caller]
    fn recv_batch_by(&self, s: &(impl AsSocket<Self> + ?Sized), msgs: &mut [RecvMsg<'_>], deadline: Timestamp) -> io::Result<Option<usize>> {
        let n = msgs.len();
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} {n} messages", s.as_descriptor());
        self.waited::<net_calls::RecvBatchBy, _>(s, ARRIVED, deadline, &detail, |fd| self.batch_received(fd, msgs))
    }

    #[track_caller]
    fn recv_errqueue(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<TxReport>> {
        self.typed::<net_calls::RecvErrqueue, _>(&|f| write!(f, "{}", s.as_descriptor()), || nothing_yet(self.kernel().recv_errqueue(fd_of(s)?)))
    }

    // A pending stamp is an error of the socket, which every wait reports, so none is asked for.
    #[track_caller]
    fn recv_errqueue_by(&self, s: &(impl AsSocket<Self> + ?Sized), deadline: Timestamp) -> io::Result<Option<TxReport>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{}", s.as_descriptor());
        self.waited::<net_calls::RecvErrqueueBy, _>(s, 0, deadline, &detail, |fd| nothing_yet(self.kernel().recv_errqueue(fd)))
    }

    #[track_caller]
    fn send_fds(&self, s: &LibcUnixSeqpacket<K>, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendFds, _>(&|f| write!(f, "{s:?} {} fds {} bytes", fds.len(), bytes.len()), || self.fds_sent(s.as_fd(), &raw_fds(fds)?, bytes))
    }

    #[track_caller]
    fn send_fds_by(&self, s: &LibcUnixSeqpacket<K>, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        self.typed::<net_calls::SendFdsBy, _>(&|f| write!(f, "{s:?} {} fds {} bytes by {deadline}", fds.len(), bytes.len()), || {
            let fds = raw_fds(fds)?;
            self.os.look_until(s.as_fd(), ROOM, deadline, || self.fds_sent(s.as_fd(), &fds, bytes))
        })
    }

    #[track_caller]
    fn recv_fds(&self, s: &LibcUnixSeqpacket<K>, buf: &mut [u8], max_fds: usize) -> io::Result<Option<(usize, Vec<LibcReceivedFd<K>>)>> {
        let room = buf.len();
        self.typed::<net_calls::RecvFds, _>(&|f| write!(f, "{s:?} {room} bytes {max_fds} fds"), || self.fds_received(s.as_fd(), buf, max_fds))
    }

    #[track_caller]
    fn recv_fds_by(&self, s: &LibcUnixSeqpacket<K>, buf: &mut [u8], max_fds: usize, deadline: Timestamp) -> io::Result<Option<(usize, Vec<LibcReceivedFd<K>>)>> {
        let room = buf.len();
        self.waited::<net_calls::RecvFdsBy, _>(s, ARRIVED, deadline, &|f| write!(f, "{s:?} {room} bytes {max_fds} fds"), |fd| self.fds_received(fd, buf, max_fds))
    }

    #[track_caller]
    fn unix_stream_send_fds(&self, s: &LibcUnixStream<K>, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>> {
        self.typed::<net_calls::UnixStreamSendFds, _>(&|f| write!(f, "{s:?} {} fds {} bytes", fds.len(), bytes.len()), || {
            self.stream_fds_sent(s.as_fd(), &raw_fds(fds)?, bytes)
        })
    }

    #[track_caller]
    fn unix_stream_send_fds_by(&self, s: &LibcUnixStream<K>, fds: &[&(dyn AsDescriptor<Self> + Sync)], bytes: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        self.typed::<net_calls::UnixStreamSendFdsBy, _>(&|f| write!(f, "{s:?} {} fds {} bytes by {deadline}", fds.len(), bytes.len()), || {
            let fds = raw_fds(fds)?;
            self.os.look_until(s.as_fd(), ROOM, deadline, || self.stream_fds_sent(s.as_fd(), &fds, bytes))
        })
    }

    #[track_caller]
    fn unix_stream_recv_fds(&self, s: &LibcUnixStream<K>, buf: &mut [u8], fds: &mut Vec<LibcReceivedFd<K>>) -> io::Result<Option<usize>> {
        let (room, spare) = (buf.len(), fds.capacity() - fds.len());
        self.typed::<net_calls::UnixStreamRecvFds, _>(&|f| write!(f, "{s:?} {room} bytes {spare} fds"), || self.stream_fds_received(s.as_fd(), buf, fds))
    }

    #[track_caller]
    fn unix_stream_recv_fds_by(&self, s: &LibcUnixStream<K>, buf: &mut [u8], fds: &mut Vec<LibcReceivedFd<K>>, deadline: Timestamp) -> io::Result<Option<usize>> {
        let (room, spare) = (buf.len(), fds.capacity() - fds.len());
        self.waited::<net_calls::UnixStreamRecvFdsBy, _>(s, ARRIVED, deadline, &|f| write!(f, "{s:?} {room} bytes {spare} fds"), |fd| self.stream_fds_received(fd, buf, fds))
    }

    #[track_caller]
    fn received_socket(&self, fd: LibcReceivedFd<K>) -> Result<LibcReceivedSocket<K>, HandBackError<LibcReceivedFd<K>>> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{fd:?}");
        let info = TypedCall::system::<net_calls::ReceivedSocket>(&detail);
        if let Err(error) = self.kernel().enter(&info) {
            return Err(HandBackError { error, value: fd });
        }
        let entered = Entered::new(self.kernel(), &info);
        let kind = self
            .kind_of(fd.as_fd())
            .and_then(|kind| kind.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the received descriptor is not a socket")));
        entered.leave(kind.as_ref().map(drop));
        match kind {
            Ok(_) => Ok(LibcReceivedSocket(fd.0)),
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
    fn peer_credentials(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<PeerCredentials> {
        self.typed::<net_calls::PeerCredentials, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.credentials_of(fd_of(s)?))
    }

    #[track_caller]
    fn take_error(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<Option<io::Error>> {
        self.typed::<net_calls::TakeError, _>(&|f| write!(f, "{}", s.as_descriptor()), || self.error_of(fd_of(s)?))
    }

    #[track_caller]
    fn shutdown(&self, s: &(impl AsSocket<Self> + ?Sized), how: Shutdown) -> io::Result<()> {
        self.typed::<net_calls::Shutdown, _>(&|f| write!(f, "{} {how:?}", s.as_descriptor()), || self.kernel().shutdown(fd_of(s)?, how))
    }

    #[track_caller]
    fn poll(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest) -> io::Result<Option<Readiness>> {
        self.typed::<net_calls::Poll, _>(&|f| write!(f, "{} {interest:?}", s.as_descriptor()), || self.os.poll_one(fd_of(s)?, interest, None))
    }

    #[track_caller]
    fn poll_by(&self, s: &(impl AsSocket<Self> + ?Sized), interest: Interest, deadline: Timestamp) -> io::Result<Option<Readiness>> {
        self.typed::<net_calls::PollBy, _>(&|f| write!(f, "{} {interest:?} by {deadline}", s.as_descriptor()), || {
            self.os.poll_one(fd_of(s)?, interest, Some(deadline))
        })
    }
}
