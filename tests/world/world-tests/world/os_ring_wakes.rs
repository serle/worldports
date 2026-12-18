//! What wakes a loop that polls a library's queue, all on one single-issuer ring: the library's
//! own descriptor, borrowed and never adopted, and a timer armed again at each expiry.

use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::Duration,
};

use worldports::{Completion, Interest, LibraryFd, PollEntry, RingOp, SingleIssuer, StatusFlag, Token, World, prelude::*};
use worldports_host::Host;

use crate::os_ring::small;

/// The library's descriptor ready.
const EVENT: Token = Token(1);
/// The keepalive interval over.
const KEEPALIVE: Token = Token(2);

/// A blocking descriptor of a library's is made non-blocking, polled, registered and watched on a
/// ring beside a one-shot timer, which fires once per arming; after it all the library's
/// descriptor is still open.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_librarys_descriptor_and_a_timer_wake_one_ring() {
    let (w, os) = (&Host, Host.os());
    let (mut channel, mut device) = UnixStream::pair().expect("a pair");
    // SAFETY: `channel` stays open while `library` lives.
    let library = unsafe { LibraryFd::borrow_raw(channel.as_raw_fd()) };
    os.fcntl_setfl(&library, StatusFlag::NonBlock, true).expect("fcntl_setfl");
    assert_eq!(os.poll(&mut [PollEntry::new(&library, Interest::READABLE)]).expect("poll"), None);

    let mut ring = os.ring_setup_single_issuer(small()).expect("ring_setup_single_issuer");
    let file = os.ring_register(&mut ring, &library).expect("ring_register");
    let mut woken = |op: Option<RingOp<'_, SingleIssuer>>, timer_in: Option<Duration>| {
        for op in op.into_iter().chain(timer_in.map(|d| RingOp::timeout(w.clock().now() + d, KEEPALIVE))) {
            os.ring_push(&mut ring, op).expect("ring_push");
        }
        os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(5)).expect("ring_enter_by");
        let mut by = Vec::new();
        while let Some(completion) = os.ring_next(&mut ring).expect("ring_next") {
            by.push(completion.token());
        }
        by
    };
    let soon = Some(Duration::from_millis(2));
    assert_eq!(woken(Some(RingOp::poll_add(&file, Interest::READABLE, EVENT)), soon), [KEEPALIVE]);
    assert_eq!(woken(None, soon), [KEEPALIVE], "armed again at its expiry");
    device.write_all(b"e").expect("an event");
    assert_eq!(woken(None, None), [EVENT]);
    assert!(os.poll(&mut [PollEntry::new(&library, Interest::READABLE)]).expect("poll").is_some());
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
    drop(ring);

    channel.read_exact(&mut [0]).expect("the library reads its event");
    assert_eq!(channel.read(&mut [0]).expect_err("empty").kind(), ErrorKind::WouldBlock, "non-blocking, and still open");
}
