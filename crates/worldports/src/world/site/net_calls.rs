//! The network part's call markers and labelled views.

use std::{io, net::SocketAddr, path::Path, vec::Vec};

use super::{At, Call, World};
use crate::{
    Timestamp,
    world::{
        AsDescriptor, AsSocket, Dcb, EthtoolChannels, EthtoolDrvInfo, EthtoolRingParam, EthtoolTsInfo, HandBackError, Interest, Interface, IpFamily, Link, Net, NetAddr, NetStats, PhcOffset, PhcTime,
        RdmaDev, RdmaSys, Readiness, RecvMsg, SendMsg, Shutdown, SockInfo, SockOpt, SocketView, TxStamp,
    },
};

calls! { Net = Net.net, net:
    ResolveBy = "net.resolve_by" => fn resolve_by(host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>>;
    Stats = "net.stats" => fn stats() -> NetStats;
    Interfaces = "net.interfaces" => fn interfaces() -> io::Result<Vec<Interface>>;
    IfNametoindex = "net.if_nametoindex" => fn if_nametoindex(ifname: &str) -> io::Result<u32>;
    RtnlGetlink = "net.rtnl_getlink" => fn rtnl_getlink(ifname: &str) -> io::Result<Link>;
    EthtoolDrvinfo = "net.ethtool_drvinfo" => fn ethtool_drvinfo(ifname: &str) -> io::Result<EthtoolDrvInfo>;
    EthtoolChannels = "net.ethtool_channels" => fn ethtool_channels(ifname: &str) -> io::Result<EthtoolChannels>;
    EthtoolRingparam = "net.ethtool_ringparam" => fn ethtool_ringparam(ifname: &str) -> io::Result<EthtoolRingParam>;
    EthtoolTsInfo = "net.ethtool_ts_info" => fn ethtool_ts_info(ifname: &str) -> io::Result<EthtoolTsInfo>;
    RdmaSysGet = "net.rdma_sys_get" => fn rdma_sys_get() -> io::Result<RdmaSys>;
    RdmaDevGet = "net.rdma_dev_get" => fn rdma_dev_get(rdma_dev: &str) -> io::Result<RdmaDev>;
    DcbGet = "net.dcb_get" => fn dcb_get(ifname: &str) -> io::Result<Dcb>;
    PhcOpen = "net.phc_open" => fn phc_open(ifname: &str) -> io::Result<P::Phc>;
    PhcGettime = "net.phc_gettime" => fn phc_gettime(phc: &P::Phc) -> io::Result<PhcTime>;
    PhcOffset = "net.phc_offset" => fn phc_offset(phc: &P::Phc, samples: u8) -> io::Result<PhcOffset>;
    TcpSocket = "net.tcp_socket" => fn tcp_socket(family: IpFamily, opts: &[SockOpt]) -> io::Result<P::TcpStream>;
    TcpListen = "net.tcp_listen" => fn tcp_listen(addr: SocketAddr, backlog: u32, opts: &[SockOpt]) -> io::Result<P::TcpListener>;
    TcpAccept = "net.tcp_accept" => fn tcp_accept(l: &P::TcpListener) -> io::Result<Option<(P::TcpStream, NetAddr)>>;
    TcpAcceptBy = "net.tcp_accept_by" => fn tcp_accept_by(l: &P::TcpListener, deadline: Timestamp) -> io::Result<Option<(P::TcpStream, NetAddr)>>;
    TcpConnectStart = "net.tcp_connect_start" => fn tcp_connect_start(addr: SocketAddr, opts: &[SockOpt]) -> io::Result<P::TcpStream>;
    TcpConnectBy = "net.tcp_connect_by" => fn tcp_connect_by(addr: SocketAddr, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<P::TcpStream>>;
    UdpBind = "net.udp_bind" => fn udp_bind(addr: SocketAddr, opts: &[SockOpt]) -> io::Result<P::UdpSocket>;
    UdpConnect = "net.udp_connect" => fn udp_connect(s: &P::UdpSocket, peer: SocketAddr) -> io::Result<()>;
    UnixStreamListen = "net.unix_stream_listen" => fn unix_stream_listen(path: &Path, backlog: u32, opts: &[SockOpt]) -> io::Result<P::UnixStreamListener>;
    UnixStreamAccept = "net.unix_stream_accept" => fn unix_stream_accept(l: &P::UnixStreamListener) -> io::Result<Option<(P::UnixStream, NetAddr)>>;
    UnixStreamAcceptBy = "net.unix_stream_accept_by" => fn unix_stream_accept_by(l: &P::UnixStreamListener, deadline: Timestamp) -> io::Result<Option<(P::UnixStream, NetAddr)>>;
    UnixStreamConnect = "net.unix_stream_connect" => fn unix_stream_connect(path: &Path, opts: &[SockOpt]) -> io::Result<Option<P::UnixStream>>;
    UnixStreamConnectBy = "net.unix_stream_connect_by" => fn unix_stream_connect_by(path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<P::UnixStream>>;
    UnixStreamPair = "net.unix_stream_pair" => fn unix_stream_pair() -> io::Result<(P::UnixStream, P::UnixStream)>;
    UnixSeqpacketListen = "net.unix_seqpacket_listen" => fn unix_seqpacket_listen(path: &Path, backlog: u32, opts: &[SockOpt]) -> io::Result<P::UnixSeqpacketListener>;
    UnixSeqpacketAccept = "net.unix_seqpacket_accept" => fn unix_seqpacket_accept(l: &P::UnixSeqpacketListener) -> io::Result<Option<(P::UnixSeqpacket, NetAddr)>>;
    UnixSeqpacketAcceptBy = "net.unix_seqpacket_accept_by" => fn unix_seqpacket_accept_by(l: &P::UnixSeqpacketListener, deadline: Timestamp) -> io::Result<Option<(P::UnixSeqpacket, NetAddr)>>;
    UnixSeqpacketConnect = "net.unix_seqpacket_connect" => fn unix_seqpacket_connect(path: &Path, opts: &[SockOpt]) -> io::Result<Option<P::UnixSeqpacket>>;
    UnixSeqpacketConnectBy = "net.unix_seqpacket_connect_by" => fn unix_seqpacket_connect_by(path: &Path, opts: &[SockOpt], deadline: Timestamp) -> io::Result<Option<P::UnixSeqpacket>>;
    UnixSeqpacketPair = "net.unix_seqpacket_pair" => fn unix_seqpacket_pair() -> io::Result<(P::UnixSeqpacket, P::UnixSeqpacket)>;
    Send = "net.send" => fn send(s: &(impl AsSocket<P> + ?Sized), buf: &[u8]) -> io::Result<Option<usize>>;
    SendBy = "net.send_by" => fn send_by(s: &(impl AsSocket<P> + ?Sized), buf: &[u8], deadline: Timestamp) -> io::Result<Option<usize>>;
    Recv = "net.recv" => fn recv(s: &(impl AsSocket<P> + ?Sized), buf: &mut [u8]) -> io::Result<Option<usize>>;
    RecvBy = "net.recv_by" => fn recv_by(s: &(impl AsSocket<P> + ?Sized), buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<usize>>;
    SendTo = "net.send_to" => fn send_to(s: &(impl AsSocket<P> + ?Sized), buf: &[u8], to: SocketAddr) -> io::Result<Option<usize>>;
    SendToBy = "net.send_to_by" => fn send_to_by(s: &(impl AsSocket<P> + ?Sized), buf: &[u8], to: SocketAddr, deadline: Timestamp) -> io::Result<Option<usize>>;
    RecvFrom = "net.recv_from" => fn recv_from(s: &(impl AsSocket<P> + ?Sized), buf: &mut [u8]) -> io::Result<Option<(usize, NetAddr)>>;
    RecvFromBy = "net.recv_from_by" => fn recv_from_by(s: &(impl AsSocket<P> + ?Sized), buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<(usize, NetAddr)>>;
    SendMsg = "net.send_msg" => fn send_msg(s: &(impl AsSocket<P> + ?Sized), msg: &SendMsg<'_>) -> io::Result<Option<usize>>;
    SendMsgBy = "net.send_msg_by" => fn send_msg_by(s: &(impl AsSocket<P> + ?Sized), msg: &SendMsg<'_>, deadline: Timestamp) -> io::Result<Option<usize>>;
    RecvMsg = "net.recv_msg" => fn recv_msg(s: &(impl AsSocket<P> + ?Sized), msg: &mut RecvMsg<'_>) -> io::Result<Option<usize>>;
    RecvMsgBy = "net.recv_msg_by" => fn recv_msg_by(s: &(impl AsSocket<P> + ?Sized), msg: &mut RecvMsg<'_>, deadline: Timestamp) -> io::Result<Option<usize>>;
    SendBatch = "net.send_batch" => fn send_batch(s: &(impl AsSocket<P> + ?Sized), msgs: &[SendMsg<'_>]) -> io::Result<Option<usize>>;
    SendBatchBy = "net.send_batch_by" => fn send_batch_by(s: &(impl AsSocket<P> + ?Sized), msgs: &[SendMsg<'_>], deadline: Timestamp) -> io::Result<Option<usize>>;
    RecvBatch = "net.recv_batch" => fn recv_batch(s: &(impl AsSocket<P> + ?Sized), msgs: &mut [RecvMsg<'_>]) -> io::Result<Option<usize>>;
    RecvBatchBy = "net.recv_batch_by" => fn recv_batch_by(s: &(impl AsSocket<P> + ?Sized), msgs: &mut [RecvMsg<'_>], deadline: Timestamp) -> io::Result<Option<usize>>;
    SendFds = "net.send_fds" => fn send_fds(s: &P::UnixSeqpacket, fds: &[&(dyn AsDescriptor<P> + Sync)], bytes: &[u8]) -> io::Result<Option<usize>>;
    SendFdsBy = "net.send_fds_by" => fn send_fds_by(s: &P::UnixSeqpacket, fds: &[&(dyn AsDescriptor<P> + Sync)], bytes: &[u8], deadline: Timestamp) -> io::Result<Option<usize>>;
    RecvFds = "net.recv_fds" => fn recv_fds(s: &P::UnixSeqpacket, buf: &mut [u8], max_fds: usize) -> io::Result<Option<(usize, Vec<P::ReceivedFd>)>>;
    RecvFdsBy = "net.recv_fds_by" => fn recv_fds_by(s: &P::UnixSeqpacket, buf: &mut [u8], max_fds: usize, deadline: Timestamp) -> io::Result<Option<(usize, Vec<P::ReceivedFd>)>>;
    ReceivedSocket = "net.received_socket" => fn received_socket(fd: P::ReceivedFd) -> Result<P::ReceivedSocket, HandBackError<P::ReceivedFd>>;
    SocketOf = "net.socket_of" => fn socket_of['a](fd: &'a (dyn AsDescriptor<P> + Sync)) -> io::Result<Option<SocketView<'a, P>>>;
    RecvErrqueue = "net.recv_errqueue" => fn recv_errqueue(s: &(impl AsSocket<P> + ?Sized)) -> io::Result<Option<TxStamp>>;
    RecvErrqueueBy = "net.recv_errqueue_by" => fn recv_errqueue_by(s: &(impl AsSocket<P> + ?Sized), deadline: Timestamp) -> io::Result<Option<TxStamp>>;
    Setsockopt = "net.setsockopt" => fn setsockopt(s: &(impl AsSocket<P> + ?Sized), opt: SockOpt) -> io::Result<()>;
    SockInfo = "net.sock_info" => fn sock_info(s: &(impl AsSocket<P> + ?Sized)) -> io::Result<SockInfo>;
    LocalAddr = "net.local_addr" => fn local_addr(s: &(impl AsSocket<P> + ?Sized)) -> io::Result<NetAddr>;
    PeerAddr = "net.peer_addr" => fn peer_addr(s: &(impl AsSocket<P> + ?Sized)) -> io::Result<NetAddr>;
    TakeError = "net.take_error" => fn take_error(s: &(impl AsSocket<P> + ?Sized)) -> io::Result<Option<io::Error>>;
    Shutdown = "net.shutdown" => fn shutdown(s: &(impl AsSocket<P> + ?Sized), how: Shutdown) -> io::Result<()>;
    Poll = "net.poll" => fn poll(s: &(impl AsSocket<P> + ?Sized), interest: Interest) -> io::Result<Option<Readiness>>;
    PollBy = "net.poll_by" => fn poll_by(s: &(impl AsSocket<P> + ?Sized), interest: Interest, deadline: Timestamp) -> io::Result<Option<Readiness>>;
}
