//! Conformance of the network's socket calls: TCP, UDP, Unix stream and sequenced-packet sockets,
//! "nothing yet" as `Ok(None)`, the accept shape, an orderly close, a refused connect, options,
//! a socket's facts, and descriptors passed and checked.

use std::{
    fs, io,
    net::SocketAddr,
    path::Path,
    time::{Duration, Instant},
};

use worldports::{FdsTruncated, Interest, IpFamily, MemfdFlags, NetAddr, ReceivedFdOf, Shutdown, SockOpt, SocketDomain, SocketKind, Timestamp, World, conformance::fds_truncation, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted, net_messages, shape};

/// The calls of `Net` that reach no `Kernel` method under their own entry: the waits (each asks
/// `Kernel::admits_real` first), the process-wide count, and the `_by` forms, which make the plain
/// call's typed call between their waits.
pub(crate) const NOT_KERNEL_CALLS: [&str; 20] = [
    "net.poll",
    "net.poll_by",
    "net.stats",
    "net.tcp_accept_by",
    "net.tcp_connect_by",
    "net.unix_stream_accept_by",
    "net.unix_stream_connect_by",
    "net.unix_seqpacket_accept_by",
    "net.unix_seqpacket_connect_by",
    "net.send_by",
    "net.recv_by",
    "net.send_to_by",
    "net.recv_from_by",
    "net.send_msg_by",
    "net.recv_msg_by",
    "net.send_batch_by",
    "net.recv_batch_by",
    "net.send_fds_by",
    "net.recv_fds_by",
    "net.recv_errqueue_by",
];

/// Whether catalogue entry `e` reaches no `Kernel` method under its own entry.
pub(crate) fn not_a_kernel_call(e: &str) -> bool {
    crate::kernel::NOT_KERNEL_CALLS.contains(&e) || NOT_KERNEL_CALLS.contains(&e)
}

/// A deadline five seconds ahead on the world's clock.
pub(crate) fn soon<W: World>(w: &W) -> Timestamp {
    w.clock().now() + Duration::from_secs(5)
}

/// The IP address of a socket's `NetAddr`.
pub(crate) fn ip(a: &NetAddr) -> SocketAddr {
    match a {
        NetAddr::Ip(a) => *a,
        other => panic!("an IP address, not {other:?}"),
    }
}

/// TCP: listen, connect both ways, accept, bytes, nothing yet, an orderly close, a refused
/// connect, options and facts.
pub(crate) fn tcp<W: World>(w: &W) -> Vec<String> {
    let (net, by) = (w.net(), soon(w));
    let mut out = Vec::new();
    let l = net.tcp_listen("127.0.0.1:0".parse().expect("an address"), 16, &[SockOpt::ReuseAddr(true)]).expect("tcp_listen");
    let at = ip(&net.local_addr(&l).expect("local_addr"));
    out.push(format!("accept with none queued {:?}", net.tcp_accept(&l).map(|a| a.is_some())));
    let started = net.tcp_connect_start(at, &[SockOpt::NoDelay(true)]).expect("tcp_connect_start");
    out.push(format!("writable once connected {:?}", net.poll_by(&started, Interest::WRITABLE, by).map(|r| r.is_some())));
    out.push(format!("no error {:?}", net.take_error(&started).map(|e| e.is_none())));
    let (desk, peer) = net.tcp_accept_by(&l, by).expect("tcp_accept_by").expect("accepted in time");
    out.push(format!("peer is the connector {}", peer == net.local_addr(&started).expect("local_addr")));
    out.push(format!("peer_addr {}", net.peer_addr(&desk).map(|a| a == peer).unwrap_or(false)));
    let mut buf = [0u8; 16];
    out.push(format!("recv with nothing {:?}", net.recv(&desk, &mut buf)));
    out.push(format!("poll with nothing {:?}", net.poll(&desk, Interest::READABLE).map(|r| r.is_some())));
    net.setsockopt(&desk, SockOpt::KeepAlive(Some(Duration::from_secs(30)))).expect("keepalive");
    net.setsockopt(&desk, SockOpt::TcpUserTimeout(Duration::from_secs(5))).expect("user timeout");
    let info = net.sock_info(&desk).expect("sock_info");
    out.push(format!("established {:?}", info.tcp.map(|t| t.state)));
    out.push(format!("send {:?}", net.send(&started, b"SPX 5912.25")));
    out.push(format!("recv_by {:?}", net.recv_by(&desk, &mut buf, by)));
    net.shutdown(&started, Shutdown::Write).expect("shutdown");
    out.push(format!("after the peer's shutdown {:?}", net.recv_by(&desk, &mut buf, by)));
    let direct = net.tcp_connect_by(at, &[], by).expect("tcp_connect_by").expect("connected in time");
    out.push(format!("connected by {}", net.tcp_accept_by(&l, by).expect("accept").is_some()));
    drop(direct);
    out.push(format!("a ring's socket {}", shape(&net.tcp_socket(IpFamily::V4, &[SockOpt::NoDelay(true)]))));
    drop(l);
    let refused = net.tcp_connect_by(at, &[], by).map(|s| s.is_some()).map_err(|e| e.kind());
    out.push(format!("a closed port {refused:?}"));
    out
}

/// UDP: datagrams to and from, a connected socket, and an empty receive that is made.
pub(crate) fn udp<W: World>(w: &W) -> Vec<String> {
    let (net, by) = (w.net(), soon(w));
    let mut out = Vec::new();
    let any: SocketAddr = "127.0.0.1:0".parse().expect("an address");
    let a = net.udp_bind(any, &[SockOpt::Broadcast(true)]).expect("udp_bind");
    let b = net.udp_bind(any, &[SockOpt::Ttl(8)]).expect("udp_bind");
    let (a_at, b_at) = (ip(&net.local_addr(&a).expect("a")), ip(&net.local_addr(&b).expect("b")));
    let mut buf = [0u8; 16];
    out.push(format!("recv_from with nothing {:?}", net.recv_from(&b, &mut buf)));
    out.push(format!("send_to {:?}", net.send_to(&a, b"quote", b_at)));
    let got = net.recv_from_by(&b, &mut buf, by).expect("recv_from_by").expect("in time");
    out.push(format!("from the sender {} {}", got.0, got.1 == NetAddr::Ip(a_at)));
    net.udp_connect(&a, b_at).expect("udp_connect");
    out.push(format!("send connected {:?}", net.send(&a, b"tick")));
    net.poll_by(&b, Interest::READABLE, by).expect("poll_by");
    out.push(format!("an empty recv takes the datagram {:?}", net.recv(&b, &mut [])));
    out.push(format!("then nothing {:?}", net.recv(&b, &mut buf)));
    out
}

/// Unix stream sockets: a named listener, connects plain and by a deadline, a pair, and a
/// second bind on the same path refused.
pub(crate) fn unix_stream<W: World>(w: &W, path: &Path) -> Vec<String> {
    let (net, by) = (w.net(), soon(w));
    let mut out = Vec::new();
    let l = net.unix_stream_listen(path, 4, &[SockOpt::RecvBuffer(1 << 16)]).expect("unix_stream_listen");
    out.push(format!("bound twice {}", shape(&net.unix_stream_listen(path, 4, &[]))));
    let c = net.unix_stream_connect(path, &[SockOpt::SendBuffer(1 << 16)]).expect("unix_stream_connect").expect("room");
    let (s, peer) = net.unix_stream_accept(&l).expect("unix_stream_accept").expect("queued");
    out.push(format!("peer {peer:?} {}", net.local_addr(&c).map(|a| a == peer).unwrap_or(false)));
    let by_deadline = net.unix_stream_connect_by(path, &[], by).expect("connect_by").expect("room");
    out.push(format!("accepted by {}", net.unix_stream_accept_by(&l, by).expect("accept_by").is_some()));
    drop(by_deadline);
    out.push(format!("send {:?}", net.send(&c, b"x")));
    let mut buf = [0u8; 4];
    out.push(format!("recv {:?}", net.recv_by(&s, &mut buf, by)));
    let (p, q) = net.unix_stream_pair().expect("unix_stream_pair");
    out.push(format!("pair {:?} {:?}", net.send(&p, b"y"), net.recv_by(&q, &mut buf, by)));
    out
}

/// Unix sequenced-packet sockets: descriptors passed over a pair and a named socket, a cut
/// message, and received descriptors checked to be sockets.
pub(crate) fn seqpacket<W: World>(w: &W, path: &Path) -> Vec<String> {
    let (net, os, by) = (w.net(), w.os(), soon(w));
    let mut out = Vec::new();
    let (a, b) = net.unix_seqpacket_pair().expect("unix_seqpacket_pair");
    let fd = os.memfd_create(c"passed", MemfdFlags::CLOEXEC).expect("memfd_create");
    let mut buf = [0u8; 8];
    out.push(format!("recv_fds with nothing {:?}", net.recv_fds(&b, &mut buf, 1).map(|r| r.is_none())));
    out.push(format!("sent {:?}", net.send_fds(&a, &[&fd], b"hi")));
    let got = net.recv_fds_by(&b, &mut buf, 4, by).expect("recv_fds_by").expect("in time");
    out.push(format!("received {} bytes {} fds", got.0, got.1.len()));
    let memfd = got.1.into_iter().next().expect("one");
    let Err(not_a_socket) = net.received_socket(memfd) else { panic!("a memfd is no socket") };
    out.push(format!("a memfd {:?}", not_a_socket.error.kind()));
    out.push(format!("socket_of a memfd {:?}", net.socket_of(&fd).map(|v| v.is_none())));
    net.send_fds_by(&a, &[&a], b"me", by).expect("send_fds_by").expect("sent");
    let (_, mut socks) = net.recv_fds_by(&b, &mut buf, 1, by).expect("recv_fds_by").expect("in time");
    let sock = net.received_socket(socks.pop().expect("one")).map_err(|e| e.error).expect("a socket");
    let view = net.socket_of(&sock).expect("socket_of").expect("a socket");
    out.push(format!("received socket {:?} {:?}", view.kind(), view.domain()));
    out.push(format!("its address {:?}", net.local_addr(&sock)));
    net.send_fds(&a, &[&fd, &fd], b"two").expect("send_fds");
    let cut = net.recv_fds_by(&b, &mut buf, 1, by).expect_err("two descriptors into room for one");
    let arrived = cut.get_ref().and_then(|e| e.downcast_ref::<FdsTruncated<ReceivedFdOf<W>>>()).map(|t| (t.bytes, t.fds.len()));
    out.push(format!("cut to room for one {arrived:?}"));
    let l = net.unix_seqpacket_listen(path, 4, &[SockOpt::RecvBuffer(1 << 16)]).expect("unix_seqpacket_listen");
    out.push(format!("bound twice {}", shape(&net.unix_seqpacket_listen(path, 4, &[]))));
    out.push(format!("accept with none queued {:?}", net.unix_seqpacket_accept(&l).map(|a| a.is_some())));
    let c = net.unix_seqpacket_connect(path, &[SockOpt::SendBuffer(1 << 16)]).expect("connect").expect("room");
    let (s, _) = net.unix_seqpacket_accept_by(&l, by).expect("accept_by").expect("queued");
    let c2 = net.unix_seqpacket_connect_by(path, &[], by).expect("connect_by").expect("room");
    drop(c2);
    out.push(format!("over the named pair {:?}", net.send_fds(&c, &[], b"x")));
    out.push(format!("read {:?}", net.recv_fds_by(&s, &mut buf, 0, by).map(|r| r.map(|(n, _)| n))));
    let accepted = net.socket_of(&s).expect("socket_of").expect("a socket");
    out.push(format!("an accepted connection {:?} {:?}", accepted.kind(), accepted.domain()));
    out
}

/// Every socket call, on one world, for its answers: what [`every_call`](crate::kernel) makes.
pub(crate) fn sockets<W: World>(w: &W, dir: &Path) -> Vec<String> {
    fs::create_dir_all(dir).expect("a directory for the sockets");
    let mut out = tcp(w);
    out.extend(udp(w));
    out.extend(unix_stream(w, &dir.join("stream.sock")));
    out.extend(seqpacket(w, &dir.join("seqpacket.sock")));
    out.extend(net_messages::messages(w));
    out.extend(net_messages::names(w));
    out
}

/// Doors: every call of `Net`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn sockets_answer_alike() {
    let dir = crate::scratch(&Host, "net");
    let host = sockets(&Host, &dir.join("host"));
    let composed = sockets(&parts! {}, &dir.join("parts"));
    let over_a_kernel = sockets(&counted(), &dir.join("kernel"));
    assert!(host.contains(&"cut to room for one Some((3, 1))".to_owned()), "{host:?}");
    assert!(host.contains(&"a closed port Err(ConnectionRefused)".to_owned()), "{host:?}");
    assert!(host.contains(&"received socket Seqpacket Unix".to_owned()), "{host:?}");
    assert!(host.contains(&"a memfd InvalidInput".to_owned()), "{host:?}");
    assert!(host.contains(&"an empty recv takes the datagram Ok(Some(0))".to_owned()), "{host:?}");
    assert!(host.contains(&"after the peer's shutdown Ok(Some(0))".to_owned()), "{host:?}");
    assert!(host.contains(&"established Some(1)".to_owned()), "{host:?}");
    alike(&host, &composed);
    alike(&host, &over_a_kernel);
}

/// The cut of a `recv_fds` holds the world's own received descriptors, on every world over the
/// real kernel.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_cut_is_the_answering_parts_own() {
    fds_truncation(&Host).expect("Host's cut");
    fds_truncation(&parts! {}).expect("a composed world's cut");
    fds_truncation(&counted()).expect("the cut over a kernel");
}

/// A plain call answers at once on a descriptor a library made blocking: every byte call passes
/// `MSG_DONTWAIT`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_borrowed_blocking_socket_never_waits() {
    use std::os::{fd::AsRawFd, unix::net::UnixDatagram};

    let (ours, _theirs) = UnixDatagram::pair().expect("a pair");
    ours.set_nonblocking(false).expect("blocking");
    // SAFETY: `ours` stays open while `library` lives.
    let library = unsafe { worldports::LibraryFd::borrow_raw(ours.as_raw_fd()) };
    let started = Instant::now();
    assert_eq!(Host.net().recv(&library, &mut [0u8; 8]).expect("recv"), None);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(
        Host.net().socket_of(&library).expect("socket_of").map(|v| (v.kind(), v.domain())),
        Some((SocketKind::Datagram, SocketDomain::Unix))
    );
}

/// A `_by` form at a deadline already passed answers `Ok(None)` at once; with a deadline ahead
/// and nothing arriving, no sooner than the deadline.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_deadline_answers_none() {
    let net = Host.net();
    let (a, _b) = net.unix_stream_pair().expect("a pair");
    let mut buf = [0u8; 8];
    assert_eq!(net.recv_by(&a, &mut buf, Host.clock().now()).expect("recv_by"), None);
    let wait = Duration::from_millis(50);
    let started = Instant::now();
    assert_eq!(net.recv_by(&a, &mut buf, Host.clock().now() + wait).expect("recv_by"), None);
    assert!(started.elapsed() >= wait, "answered after {:?}", started.elapsed());
}

/// A send to a closed peer answers `BrokenPipe`, never a `SIGPIPE`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_send_to_a_closed_peer_is_broken_pipe() {
    let net = Host.net();
    let (a, b) = net.unix_stream_pair().expect("a pair");
    drop(b);
    assert_eq!(net.send(&a, b"x").map_err(|e| e.kind()), Err(io::ErrorKind::BrokenPipe));
}

/// A Unix connect to a listener whose backlog is full answers `Ok(None)`; the `_by` form
/// connects once the listener accepts.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_full_backlog_is_nothing_yet() {
    let net = Host.net();
    let dir = crate::scratch(&Host, "backlog");
    fs::create_dir_all(&dir).expect("a directory for the socket");
    let path = dir.join("full.sock");
    let l = net.unix_stream_listen(&path, 0, &[]).expect("listen");
    let mut held = Vec::new();
    let full = loop {
        match net.unix_stream_connect(&path, &[]).expect("connect") {
            Some(c) => held.push(c),
            None => break true,
        }
        assert!(held.len() < 64, "the backlog never filled");
    };
    assert!(full);
    let accepter = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        let net = Host.net();
        while net.unix_stream_accept(&l).expect("accept").is_some() {}
        l
    });
    let deadline = Host.clock().now() + Duration::from_secs(5);
    assert!(net.unix_stream_connect_by(&path, &[], deadline).expect("connect_by").is_some());
    drop(accepter.join().expect("the accepter"));
}

/// A Unix socket path with a NUL byte is refused, not cut short at the NUL.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_unix_path_with_a_nul_is_refused() {
    let e = Host.net().unix_stream_connect(Path::new("spx\0close"), &[]).expect_err("refused");
    assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
}
