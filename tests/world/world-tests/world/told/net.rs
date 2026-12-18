//! Every call of the network part, each made once at a site.

use core::ptr::NonNull;
use std::{net::SocketAddr, time::Duration};

use worldports::{
    AsSocket, DevlinkHandle, DevmemBinding, DevmemTokens, DmaBuf, Interest, IpFamily, MapFlags, MemfdFlags, NetAddr, Prot, QueueType, RecvMsg, SendMeta, SendMsg, Shutdown, SockOpt, World,
    XdpUmemConfig, conformance::Breach, net_calls, prelude::*,
};

use super::{Lines, told};
use crate::scratch;

/// Sockets, every connect and accept, and every send and receive; its answer is the lines the calls
/// were made on. Each `_by` form that can find nothing is given a wait to make.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn sockets<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let far = w.clock().now() + Duration::from_secs(10);
    let any: SocketAddr = "127.0.0.1:0".parse().expect("an address");
    let dir = scratch(w, "told-net");
    w.fs().create_dir_all(&dir).expect("mkdir");

    let l = told!(lines, w, net_calls::TcpListen, tcp_listen(any, 4, &[])).expect("tcp_listen");
    let Ok(NetAddr::Ip(at)) = told!(lines, w, net_calls::LocalAddr, local_addr(&l)) else {
        panic!("an IP address")
    };
    let _ = told!(lines, w, net_calls::TcpSocket, tcp_socket(IpFamily::V4, &[]));
    let _ = told!(lines, w, net_calls::TcpAccept, tcp_accept(&l));
    let _ = told!(lines, w, net_calls::TcpAcceptBy, tcp_accept_by(&l, soon(w)));
    let _ = told!(lines, w, net_calls::TcpConnectStart, tcp_connect_start(at, &[]));
    let desk = told!(lines, w, net_calls::TcpConnectBy, tcp_connect_by(at, &[SockOpt::NoDelay(true)], far))
        .expect("tcp_connect_by")
        .expect("in time");
    let _ = told!(lines, w, net_calls::PeerAddr, peer_addr(&desk));
    let _ = told!(lines, w, net_calls::PeerCredentials, peer_credentials(&desk));
    let _ = told!(lines, w, net_calls::SockInfo, sock_info(&desk));
    let _ = told!(lines, w, net_calls::TakeError, take_error(&desk));
    let _ = told!(lines, w, net_calls::Setsockopt, setsockopt(&desk, SockOpt::NoDelay(true)));
    let _ = told!(lines, w, net_calls::Poll, poll(&desk, Interest::READABLE));
    let _ = told!(lines, w, net_calls::PollBy, poll_by(&desk, Interest::READABLE, soon(w)));
    let _ = told!(lines, w, net_calls::SocketOf, socket_of(&desk));
    let mut fragments = Vec::new();
    let _ = told!(lines, w, net_calls::RecvDevmem, recv_devmem(&desk, &mut [0; 16], &mut fragments));
    // SAFETY: `desk` never received into a dma-buf, so token 1 names no fragment of it.
    let _ = unsafe { told!(lines, w, net_calls::DevmemDontneed, devmem_dontneed(&desk, &[DevmemTokens::one(1)])) };
    let _ = told!(lines, w, net_calls::Shutdown, shutdown(&desk, Shutdown::Write));

    let u = told!(lines, w, net_calls::UdpBind, udp_bind(any, &[])).expect("udp_bind");
    let Ok(NetAddr::Ip(to)) = w.net().local_addr(&u) else { panic!("an IP address") };
    let _ = told!(lines, w, net_calls::UdpConnect, udp_connect(&u, to));
    datagrams(w, lines, &u, to);

    let path = dir.join("stream");
    let l = told!(lines, w, net_calls::UnixStreamListen, unix_stream_listen(&path, 0, &[])).expect("unix_stream_listen");
    let _ = told!(lines, w, net_calls::UnixStreamAcceptBy, unix_stream_accept_by(&l, soon(w)));
    // A backlog of 0 holds one connection: the second connect finds it full.
    let _first = told!(lines, w, net_calls::UnixStreamConnect, unix_stream_connect(&path, &[])).expect("unix_stream_connect");
    let _ = told!(lines, w, net_calls::UnixStreamConnectBy, unix_stream_connect_by(&path, &[SockOpt::SendBuffer(1 << 16)], soon(w)));
    let _ = told!(lines, w, net_calls::UnixStreamAccept, unix_stream_accept(&l));
    let (a, b) = told!(lines, w, net_calls::UnixStreamPair, unix_stream_pair()).expect("unix_stream_pair");
    let mut fds = Vec::with_capacity(1);
    let _ = told!(lines, w, net_calls::UnixStreamRecvFdsBy, unix_stream_recv_fds_by(&b, &mut [0; 8], &mut fds, soon(w)));
    let _ = told!(lines, w, net_calls::UnixStreamSendFds, unix_stream_send_fds(&a, &[&a], b"SPX"));
    let _ = told!(lines, w, net_calls::UnixStreamRecvFds, unix_stream_recv_fds(&b, &mut [0; 8], &mut fds));
    while w.net().send(&a, &[0; 4096]).expect("send").is_some() {}
    let _ = told!(lines, w, net_calls::UnixStreamSendFdsBy, unix_stream_send_fds_by(&a, &[&a], &[0; 4096], soon(w)));

    let path = dir.join("seqpacket");
    let l = told!(lines, w, net_calls::UnixSeqpacketListen, unix_seqpacket_listen(&path, 0, &[])).expect("unix_seqpacket_listen");
    let _ = told!(lines, w, net_calls::UnixSeqpacketAcceptBy, unix_seqpacket_accept_by(&l, soon(w)));
    let _first = told!(lines, w, net_calls::UnixSeqpacketConnect, unix_seqpacket_connect(&path, &[])).expect("unix_seqpacket_connect");
    let _ = told!(lines, w, net_calls::UnixSeqpacketConnectBy, unix_seqpacket_connect_by(&path, &[SockOpt::SendBuffer(1 << 16)], soon(w)));
    let _ = told!(lines, w, net_calls::UnixSeqpacketAccept, unix_seqpacket_accept(&l));
    let (a, b) = told!(lines, w, net_calls::UnixSeqpacketPair, unix_seqpacket_pair()).expect("unix_seqpacket_pair");
    let _ = told!(lines, w, net_calls::RecvFdsBy, recv_fds_by(&b, &mut [0; 8], 1, soon(w)));
    let _ = told!(lines, w, net_calls::SendFds, send_fds(&a, &[&a], b"SPX"));
    let (_, mut fds) = told!(lines, w, net_calls::RecvFds, recv_fds(&b, &mut [0; 8], 1)).expect("recv_fds").expect("sent");
    let _ = told!(lines, w, net_calls::ReceivedSocket, received_socket(fds.pop().expect("one")));
    let _ = w.net().send_fds(&a, &[&a], b"SPX");
    if let Ok(Some((_, mut fds))) = w.net().recv_fds(&b, &mut [0; 8], 1)
        && let Some(fd) = fds.pop()
    {
        let binding = DevmemBinding::new(u32::MAX, fd);
        // SAFETY: `desk` is a loopback connection with no TCP-MD5 or TCP-AO key, over `lo`, whose
        // scatter-gather is on; the id names no send binding.
        let _ = unsafe { told!(lines, w, net_calls::SendDevmem, send_devmem(&desk, &binding, 0..64)) };
    }
    while w.net().send(&a, &[0; 4096]).expect("send").is_some() {}
    let _ = told!(lines, w, net_calls::SendFdsBy, send_fds_by(&a, &[&a], &[0; 4096], soon(w)));
    full(w, lines, &a);
    Ok(lines.text())
}

/// A message of `bytes`, with nothing asked of how it travels.
fn plain(bytes: &[u8]) -> SendMsg<'_> {
    SendMsg { bytes, meta: SendMeta::default() }
}

/// The sends and receives of `s`, a datagram socket connected to itself at `to`.
fn datagrams<W: World>(w: &W, lines: &mut Lines, s: &impl AsSocket<W::Net>, to: SocketAddr) {
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let (msg, mut buf) = (plain(b"SPX"), [0; 8]);
    // Nothing has arrived yet: each wait reaches its deadline.
    let _ = told!(lines, w, net_calls::RecvBy, recv_by(s, &mut buf, soon(w)));
    let _ = told!(lines, w, net_calls::RecvFromBy, recv_from_by(s, &mut buf, soon(w)));
    let _ = told!(lines, w, net_calls::RecvMsgBy, recv_msg_by(s, &mut RecvMsg::new(&mut buf), soon(w)));
    let _ = told!(lines, w, net_calls::RecvBatchBy, recv_batch_by(s, &mut [RecvMsg::new(&mut buf)], soon(w)));
    let _ = told!(lines, w, net_calls::RecvErrqueueBy, recv_errqueue_by(s, soon(w)));
    let _ = told!(lines, w, net_calls::RecvErrqueue, recv_errqueue(s));
    let _ = told!(lines, w, net_calls::Send, send(s, b"SPX"));
    let _ = told!(lines, w, net_calls::SendTo, send_to(s, b"SPX", to));
    let _ = told!(lines, w, net_calls::SendToBy, send_to_by(s, b"SPX", to, soon(w)));
    let _ = told!(lines, w, net_calls::SendMsg, send_msg(s, &msg));
    let _ = told!(lines, w, net_calls::SendBatch, send_batch(s, &[plain(b"SPX")]));
    let _ = told!(lines, w, net_calls::Recv, recv(s, &mut buf));
    let _ = told!(lines, w, net_calls::RecvFrom, recv_from(s, &mut buf));
    let _ = told!(lines, w, net_calls::RecvMsg, recv_msg(s, &mut RecvMsg::new(&mut buf)));
    let _ = told!(lines, w, net_calls::RecvBatch, recv_batch(s, &mut [RecvMsg::new(&mut buf)]));
}

/// The sends on `s`, whose send buffer is full: each waits until its deadline.
fn full<W: World>(w: &W, lines: &mut Lines, s: &impl AsSocket<W::Net>) {
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let page = [0; 4096];
    let _ = told!(lines, w, net_calls::SendBy, send_by(s, &page, soon(w)));
    let _ = told!(lines, w, net_calls::SendMsgBy, send_msg_by(s, &plain(&page), soon(w)));
    let _ = told!(lines, w, net_calls::SendBatchBy, send_batch_by(s, &[plain(&page)], soon(w)));
}

/// The names and the machine's facts, on the loopback interface, which has no clock and no RDMA
/// device: a refusal is told like any answer.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn facts<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let far = w.clock().now() + Duration::from_secs(10);
    let _ = told!(lines, w, net_calls::ResolveBy, resolve_by("127.0.0.1", 5912, far));
    let lookup = told!(lines, w, net_calls::ResolveStart, resolve_start("127.0.0.1", 5912)).expect("a lookup");
    let _ = told!(lines, w, net_calls::Resolve, resolve(&lookup));
    drop(lookup);
    let _ = told!(lines, w, net_calls::Stats, stats());
    let _ = told!(lines, w, net_calls::Interfaces, interfaces());
    let _ = told!(lines, w, net_calls::IfNametoindex, if_nametoindex("lo"));
    let _ = told!(lines, w, net_calls::RtnlGetlink, rtnl_getlink("lo"));
    let _ = told!(lines, w, net_calls::EthtoolDrvinfo, ethtool_drvinfo("lo"));
    let _ = told!(lines, w, net_calls::EthtoolChannels, ethtool_channels("lo"));
    let _ = told!(lines, w, net_calls::EthtoolRingSizes, ethtool_ring_sizes("lo"));
    let _ = told!(lines, w, net_calls::EthtoolTsInfo, ethtool_ts_info("lo"));
    let _ = told!(lines, w, net_calls::RdmaSysGet, rdma_sys_get());
    let _ = told!(lines, w, net_calls::RdmaDevGet, rdma_dev_get("none"));
    let _ = told!(lines, w, net_calls::NetdevQueueGet, netdev_queue_get(1, 0, QueueType::Rx));
    let _ = told!(lines, w, net_calls::NetdevQueues, netdev_queues(1));
    let _ = told!(lines, w, net_calls::DcbGet, dcb_get("lo"));
    let _ = told!(lines, w, net_calls::XdpFeaturesGet, xdp_features(1));
    let _ = told!(lines, w, net_calls::EthtoolRingsGet, ethtool_rings("lo"));
    let _ = told!(lines, w, net_calls::EthtoolFeaturesGet, ethtool_features("lo"));
    let _ = told!(lines, w, net_calls::DevlinkPorts, devlink_ports());
    let nobody = DevlinkHandle::new("pci".into(), "0000:ff:1f.7".into());
    let _ = told!(lines, w, net_calls::DevlinkEswitchMode, devlink_eswitch_mode(&nobody));
    let _ = told!(lines, w, net_calls::DevlinkInfoGet, devlink_info(&nobody));
    if let Ok(fd) = w.os().memfd_create(c"told-devmem", MemfdFlags::CLOEXEC) {
        let buf = DmaBuf::from_exported(fd, 4096);
        // SAFETY: the memfd is never mapped, so no reference points into it whatever a card writes.
        let _ = unsafe { told!(lines, w, net_calls::DevmemBindRx, devmem_bind_rx(u32::MAX, &[0], &buf)) };
        let _ = told!(lines, w, net_calls::DevmemBindTx, devmem_bind_tx(1, &buf));
    }
    let _ = told!(lines, w, net_calls::PhcOpen, phc_open("lo"));
    let _ = told!(lines, w, net_calls::XdpUmem, xdp_umem(&XdpUmemConfig::default()));
    let small = XdpUmemConfig {
        chunks: 4,
        ..XdpUmemConfig::default()
    };
    if let Ok(map) = w.os().mmap_anon(4 * 4096, Prot::READ_WRITE, MapFlags::PRIVATE) {
        let base = NonNull::new(map.as_ptr()).expect("a mapping's address");
        // SAFETY: the range is `map`, readable and writable, which outlives the UMEM (dropped
        // in this statement) and is reached through nothing else.
        let _ = unsafe { told!(lines, w, net_calls::XdpUmemOverRaw, xdp_umem_over_raw(base, &small)) };
        let _ = told!(lines, w, net_calls::XdpUmemOver, xdp_umem_over(map, 0, &small));
    }
    if let Ok(s) = w.net().udp_bind("127.0.0.1:0".parse().expect("an address"), &[]) {
        let _ = told!(lines, w, net_calls::XdpStatistics, xdp_statistics(&s));
        let _ = told!(lines, w, net_calls::XdpOptions, xdp_options(&s));
    }
    Ok(lines.text())
}
