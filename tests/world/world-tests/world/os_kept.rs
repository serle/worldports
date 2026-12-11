//! A description the world keeps non-blocking, a listening socket or an eventfd, stays so through
//! every handle that names it, so the `_by` calls on it end at their deadlines; and the eventfd
//! writes refuse a descriptor of any other kind.

use std::{
    io::{self, ErrorKind, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    os::fd::{AsFd, OwnedFd},
    sync::mpsc,
    thread,
    time::Duration,
};

use worldports::{AsDescriptor, EventfdFlags, StatusFlag, StatusFlags, prelude::*};
use worldports_host::{Host, LibcNet};

/// The bound a `_by` call is given.
const SOON: Duration = Duration::from_millis(100);

/// How long a call bounded at [`SOON`] may take before the test calls it hung.
const HUNG: Duration = Duration::from_secs(3);

type HostOs = <Host as World>::Os;

/// Turns `NonBlock` off through `fd`: the answer, and whether the description still reads
/// non-blocking.
fn try_blocking(fd: &(impl AsDescriptor<HostOs> + ?Sized)) -> (Result<(), ErrorKind>, bool) {
    let os = Host.os();
    let answer = os.fcntl_setfl(fd, StatusFlag::NonBlock, false).map_err(|e| e.kind());
    (answer, os.fcntl_getfl(fd).expect("fcntl_getfl").contains(StatusFlags::NONBLOCK))
}

/// Runs `call` on a thread and answers its result, or `None` when it has not answered after
/// [`HUNG`], once `rescue` has freed it.
fn bounded<T: Send>(call: impl FnOnce() -> T + Send, rescue: impl FnOnce()) -> Option<T> {
    thread::scope(|s| {
        let (tx, rx) = mpsc::channel();
        s.spawn(move || {
            let _ = tx.send(call());
        });
        rx.recv_timeout(HUNG).ok().or_else(|| {
            rescue();
            let _ = rx.recv();
            None
        })
    })
}

/// Sends `fd` over a Unix seqpacket pair and answers the descriptor received.
fn passed(fd: &(dyn AsDescriptor<LibcNet> + Sync)) -> <LibcNet as Net>::ReceivedFd {
    let net = Host.net();
    let (a, b) = net.unix_seqpacket_pair().expect("a pair");
    net.send_fds(&a, &[fd], b"x").expect("send_fds").expect("room");
    let mut buf = [0u8; 1];
    let (_, mut got) = net.recv_fds(&b, &mut buf, 1).expect("recv_fds").expect("a message");
    got.pop().expect("one descriptor")
}

#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_listener_stays_non_blocking_through_every_handle() {
    let net = Host.net();
    let l = net.tcp_listen("127.0.0.1:0".parse().expect("an address"), 4, &[]).expect("tcp_listen");
    let dup: OwnedFd = l.as_fd().try_clone_to_owned().expect("a duplicate");
    let received = passed(&l);
    let answers = [try_blocking(&l), try_blocking(&l.as_fd()), try_blocking(&dup), try_blocking(&received)];
    assert_eq!(answers, [(Err(ErrorKind::InvalidInput), true); 4], "the listener, a borrowed view, a duplicate, a received one");
    let at = TcpListener::from(dup).local_addr().expect("an address");
    let accepted = bounded(
        || net.tcp_accept_by(&l, Host.clock().now() + SOON).map(|o| o.is_some()).map_err(|e| e.kind()),
        || drop(TcpStream::connect(at)),
    );
    assert_eq!(accepted, Some(Ok(false)), "an accept by a deadline ends at it");
}

#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn an_eventfd_stays_non_blocking_through_every_handle() {
    let os = Host.os();
    let e = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let dup: OwnedFd = e.as_fd().try_clone_to_owned().expect("a duplicate");
    let received = passed(&e);
    let answers = [try_blocking(&e), try_blocking(&e.as_fd()), try_blocking(&dup), try_blocking(&received)];
    assert_eq!(answers, [(Err(ErrorKind::InvalidInput), true); 4], "the eventfd, a borrowed view, a duplicate, a received one");
    os.eventfd_write(&e.as_fd(), u64::MAX - 1).expect("eventfd_write").expect("room");
    let written = bounded(|| os.eventfd_write_by(&e.as_fd(), 1, Host.clock().now() + SOON).map_err(|e| e.kind()), || drop(os.eventfd_read(&e)));
    assert_eq!(written, Some(Ok(None)), "a write by a deadline on a full count ends at it");
}

#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn other_descriptors_may_be_made_blocking_and_the_eventfd_writes_refuse_them() {
    let (net, os) = (Host.net(), Host.os());
    let s = net.udp_bind("127.0.0.1:0".parse().expect("an address"), &[]).expect("udp_bind");
    os.fcntl_setfl(&s, StatusFlag::NonBlock, true).expect("non-blocking");
    assert_eq!(try_blocking(&s), (Ok(()), false), "a socket that is not listening");
    let (mut r, w) = io::pipe().expect("a pipe");
    os.fcntl_setfl(&w, StatusFlag::NonBlock, true).expect("non-blocking");
    while (&w).write(&[0; 4096]).is_ok() {}
    assert_eq!(try_blocking(&w), (Ok(()), false), "a pipe");
    let refused = bounded(
        || {
            [
                os.eventfd_write(&w, 1).map_err(|e| e.kind()),
                os.eventfd_write_by(&w, 1, Host.clock().now() + SOON).map_err(|e| e.kind()),
            ]
        },
        || drop(r.read(&mut [0; 65536])),
    );
    assert_eq!(refused, Some([Err(ErrorKind::InvalidInput); 2]), "a full blocking pipe is no eventfd");
    let l = net.tcp_listen("127.0.0.1:0".parse().expect("an address"), 4, &[]).expect("tcp_listen");
    assert_eq!(
        os.eventfd_write(&l, 1).map_err(|e| e.kind()),
        Err(ErrorKind::InvalidInput),
        "a listener the world keeps non-blocking is no eventfd"
    );
}
