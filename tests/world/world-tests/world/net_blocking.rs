//! The waiting rule on descriptors the part did not make non-blocking: every plain send and
//! receive answers `Ok(None)` at once, and a `_by` form on a socket that stays ready ends at its
//! deadline.

use std::{
    fs,
    io::{self, ErrorKind},
    net::{TcpListener, TcpStream},
    os::{
        fd::{AsRawFd, BorrowedFd, RawFd},
        unix::net::UnixDatagram,
    },
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use worldports::{AsDescriptor, LibraryFd, RecvMsg, SendMsg, SockOpt, TimestampFlags, prelude::*};
use worldports_host::{Host, LibcNet};

use crate::net::ip;

/// How long a plain call may take before the test calls it a wait.
const AT_ONCE: Duration = Duration::from_secs(5);

/// Runs `calls` on a thread and answers what they answered: a panic if they have not answered
/// by [`AT_ONCE`], since a call that waits on a blocking descriptor waits for good.
fn answered_at_once<T: Send + 'static>(calls: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(calls());
    });
    rx.recv_timeout(AT_ONCE).expect("a plain call waited on a blocking descriptor")
}

/// Fills `fd`'s send room, so a send that waits would wait for good.
fn fill(fd: RawFd) {
    let chunk = [0u8; 4096];
    loop {
        // SAFETY: `fd` is open; `chunk` is readable for its length.
        let n = unsafe { libc::send(fd, chunk.as_ptr().cast(), chunk.len(), libc::MSG_DONTWAIT) };
        if n < 0 {
            assert_eq!(io::Error::last_os_error().kind(), ErrorKind::WouldBlock, "filled");
            return;
        }
    }
}

/// Clears `O_NONBLOCK` on `fd`.
fn make_blocking(fd: BorrowedFd<'_>) {
    // SAFETY: `fd` is open; `F_GETFL` takes no pointer.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0, "F_GETFL");
    // SAFETY: as above; `F_SETFL` takes an int.
    assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) }, 0, "F_SETFL");
}

/// The descriptor of one of `Host`'s sockets.
fn fd_of(s: &impl AsDescriptor<LibcNet>) -> BorrowedFd<'_> {
    s.as_descriptor().fd().expect("a descriptor")
}

/// Every plain receive answers `Ok(None)` on a blocking datagram socket with nothing queued, and
/// a read of its error queue, which a Unix socket does not have, `InvalidInput`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn every_receive_on_a_blocking_socket_answers_at_once() {
    let (ours, theirs) = UnixDatagram::pair().expect("a pair");
    ours.set_nonblocking(false).expect("blocking");
    let answers = answered_at_once(move || {
        let net = Host.net();
        // SAFETY: `ours` stays open while `library` lives: both are in this closure.
        let library = unsafe { LibraryFd::borrow_raw(ours.as_raw_fd()) };
        let mut buf = [0u8; 8];
        let mut bufs = [[0u8; 8]; 2];
        let mut msgs: Vec<RecvMsg<'_>> = bufs.iter_mut().map(|b| RecvMsg::new(b)).collect();
        let answers = [
            format!("recv {:?}", net.recv(&library, &mut buf).map_err(|e| e.kind())),
            format!("recv_from {:?}", net.recv_from(&library, &mut buf).map_err(|e| e.kind())),
            format!("recv_msg {:?}", net.recv_msg(&library, &mut RecvMsg::new(&mut buf)).map_err(|e| e.kind())),
            format!("recv_batch {:?}", net.recv_batch(&library, &mut msgs).map_err(|e| e.kind())),
            format!("recv_errqueue {:?}", net.recv_errqueue(&library).map_err(|e| e.kind())),
        ];
        drop((theirs, ours));
        answers
    });
    assert_eq!(
        answers,
        ["recv Ok(None)", "recv_from Ok(None)", "recv_msg Ok(None)", "recv_batch Ok(None)", "recv_errqueue Err(InvalidInput)"]
    );
}

/// Every plain send answers `Ok(None)` on a blocking TCP socket whose send room is full, and so
/// does a read of its empty error queue.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn every_send_on_a_full_blocking_socket_answers_at_once() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let ours = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
    let (theirs, _) = listener.accept().expect("accept");
    let to = ours.peer_addr().expect("peer");
    fill(ours.as_raw_fd());
    let answers = answered_at_once(move || {
        let net = Host.net();
        // SAFETY: `ours` stays open while `library` lives: both are in this closure.
        let library = unsafe { LibraryFd::borrow_raw(ours.as_raw_fd()) };
        let bytes = [7u8; 4096];
        let msg = SendMsg {
            bytes: &bytes,
            meta: Default::default(),
        };
        let answers = [
            format!("send {:?}", net.send(&library, &bytes).map_err(|e| e.kind())),
            format!("send_to {:?}", net.send_to(&library, &bytes, to).map_err(|e| e.kind())),
            format!("send_msg {:?}", net.send_msg(&library, &msg).map_err(|e| e.kind())),
            format!("send_batch {:?}", net.send_batch(&library, &[msg, msg]).map_err(|e| e.kind())),
            format!("recv_errqueue {:?}", net.recv_errqueue(&library).map_err(|e| e.kind())),
        ];
        drop((theirs, ours));
        answers
    });
    assert_eq!(answers, ["send Ok(None)", "send_to Ok(None)", "send_msg Ok(None)", "send_batch Ok(None)", "recv_errqueue Ok(None)"]);
}

/// `send_fds` on a full blocking seqpacket socket, and `recv_fds` on an empty one, answer
/// `Ok(None)` at once.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn descriptor_passing_on_a_blocking_socket_answers_at_once() {
    let net = Host.net();
    let (a, b) = net.unix_seqpacket_pair().expect("a pair");
    for s in [&a, &b] {
        make_blocking(fd_of(s));
    }
    fill(fd_of(&a).as_raw_fd());
    let answers = answered_at_once(move || {
        let net = Host.net();
        let mut buf = [0u8; 8];
        let answers = [
            format!("send_fds {:?}", net.send_fds(&a, &[&b], b"x").map(|n| n.is_some()).map_err(|e| e.kind())),
            format!("recv_fds {:?}", net.recv_fds(&a, &mut buf, 1).map(|r| r.map(|(n, _)| n)).map_err(|e| e.kind())),
        ];
        drop((a, b));
        answers
    });
    assert_eq!(answers, ["send_fds Ok(false)", "recv_fds Ok(None)"]);
}

/// A connected UDP socket whose peer refused leaves an error pending, which keeps the socket
/// ready: `recv_errqueue_by` still answers by its deadline, the error once, then `Ok(None)`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_stamp_wait_on_a_refused_socket_ends_by_its_deadline() {
    let net = Host.net();
    let closed = {
        let probe = net.udp_bind("127.0.0.1:0".parse().expect("an address"), &[]).expect("udp_bind");
        ip(&net.local_addr(&probe).expect("addr"))
    };
    let stamps = TimestampFlags::TX_SOFTWARE | TimestampFlags::SOFTWARE | TimestampFlags::OPT_ID | TimestampFlags::OPT_TSONLY;
    let s = net.udp_bind("127.0.0.1:0".parse().expect("an address"), &[SockOpt::Timestamping(stamps)]).expect("udp_bind");
    net.udp_connect(&s, closed).expect("udp_connect");
    net.send(&s, b"SPX").expect("send");
    let bound = Duration::from_millis(200);
    let started = Instant::now();
    let mut answers = Vec::new();
    for _ in 0..4 {
        let at = Instant::now();
        let answer = net.recv_errqueue_by(&s, Host.clock().now() + bound);
        assert!(at.elapsed() < bound + Duration::from_millis(500), "a wait past its deadline: {:?}", at.elapsed());
        answers.push(answer.map(|a| a.map(|_| "stamp")).map_err(|e| e.kind()));
    }
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(answers.contains(&Err(ErrorKind::ConnectionRefused)), "the refusal is answered once: {answers:?}");
    assert_eq!(answers.last(), Some(&Ok(None)), "then the deadline: {answers:?}");
}

/// The descriptors this process has open.
fn open_fds() -> usize {
    fs::read_dir("/proc/self/fd").expect("/proc/self/fd").count()
}

/// Descriptors a peer attaches to a message read by `recv_msg` or `recv_batch`, which have no
/// place for them, are closed, not left open in this process.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn descriptors_a_message_call_does_not_hand_back_are_closed() {
    let net = Host.net();
    let (a, b) = net.unix_seqpacket_pair().expect("a pair");
    let eight: Vec<_> = (0..8).map(|_| net.unix_seqpacket_pair().expect("a pair").0).collect();
    let fds: Vec<&(dyn AsDescriptor<LibcNet> + Sync)> = eight.iter().map(|s| s as &(dyn AsDescriptor<LibcNet> + Sync)).collect();
    let before = open_fds();
    let mut buf = [0u8; 8];
    net.send_fds(&a, &fds, b"x").expect("send_fds").expect("room");
    assert_eq!(net.recv_msg(&b, &mut RecvMsg::new(&mut buf)).expect("recv_msg"), Some(1));
    assert_eq!(open_fds(), before, "the 8 descriptors recv_msg received are closed");
    net.send_fds(&a, &fds, b"y").expect("send_fds").expect("room");
    let mut msgs = [RecvMsg::new(&mut buf)];
    assert_eq!(net.recv_batch(&b, &mut msgs).expect("recv_batch"), Some(1));
    assert_eq!(open_fds(), before, "and so are recv_batch's");
}

/// With `IP_RECVERR` on, the refusal arrives as an ICMP entry on the error queue, which
/// `recv_errqueue` answers as its error, not as an empty stamp.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn an_icmp_entry_answers_its_error() {
    let net = Host.net();
    let closed = {
        let probe = net.udp_bind("127.0.0.1:0".parse().expect("an address"), &[]).expect("udp_bind");
        ip(&net.local_addr(&probe).expect("addr"))
    };
    let s = net.udp_bind("127.0.0.1:0".parse().expect("an address"), &[]).expect("udp_bind");
    let on: libc::c_int = 1;
    // SAFETY: the descriptor is open; `on` is a live `int` of the length given.
    let set = unsafe { libc::setsockopt(fd_of(&s).as_raw_fd(), libc::IPPROTO_IP, libc::IP_RECVERR, (&raw const on).cast(), 4) };
    assert_eq!(set, 0, "IP_RECVERR");
    net.udp_connect(&s, closed).expect("udp_connect");
    net.send(&s, b"SPX").expect("send");
    let answer = net.recv_errqueue_by(&s, Host.clock().now() + Duration::from_secs(5));
    assert_eq!(answer.map_err(|e| e.kind()), Err(ErrorKind::ConnectionRefused));
}
