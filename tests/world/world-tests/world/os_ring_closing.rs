//! Conformance of a closing fixed file under a chain, and of what each operation keeps for
//! itself: a wait that counts only the program's completions, the ring's repeated cancel
//! reaching a link issued after the unregister, each operation's own scratch, and a completion
//! dropped in a forked child changing nothing the parent sees.

use std::{
    io::Read as _,
    net::{TcpListener, TcpStream},
    os::{fd::AsFd, unix::net::UnixStream},
    time::{Duration, Instant},
};

use worldports::{EventfdFlags, Interest, RingConfig, RingOp, Token, World, prelude::*};
use worldports_host::Host;

use crate::os_ring::small;

/// The CPU time the calling thread has used.
fn thread_cpu() -> Duration {
    let mut u = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: `u` is a writable `struct rusage`, which `getrusage` fills on success.
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_THREAD, u.as_mut_ptr()) }, 0, "getrusage");
    // SAFETY: `getrusage` succeeded, so it wrote the whole struct.
    let u = unsafe { u.assume_init() };
    let of = |t: libc::timeval| Duration::new(t.tv_sec.unsigned_abs(), u32::try_from(t.tv_usec).unwrap_or(0) * 1000);
    of(u.ru_utime) + of(u.ru_stime)
}

/// A chain whose link names an entry unregistered while its head waits: `ring_enter_by` sleeps
/// until the head ends, neither answering on each of the ring's own cancels nor pushing them
/// again and again while nothing else moves.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_wait_counts_only_the_programs_completions() {
    let w = Host;
    let os = w.os();
    let mut ring = os.ring_setup(RingConfig { files: 4, ..small() }).expect("ring_setup");
    let quiet = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let f = os.ring_register(&mut ring, &quiet).expect("ring_register");
    let (start, cpu) = (Instant::now(), thread_cpu());
    let head_at = w.clock().now() + Duration::from_millis(300);
    os.ring_push_chain(&mut ring, [RingOp::timeout(head_at, Token(1)), RingOp::poll_add(&f, Interest::READABLE, Token(2))])
        .map_err(|e| e.error)
        .expect("ring_push_chain");
    os.ring_submit(&mut ring).expect("ring_submit");
    os.ring_unregister(&mut ring, f).expect("ring_unregister");
    let mut enters = 0_u32;
    let mut seen = Vec::new();
    // Bounded by a call count: a wait that answered on the ring's own completions would make
    // hundreds of thousands of calls in the 300 ms.
    while seen.len() < 2 && enters < 16 {
        os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(2)).expect("ring_enter_by");
        enters += 1;
        while let Some(c) = os.ring_next(&mut ring).expect("ring_next") {
            seen.push(c.token().0);
        }
    }
    assert_eq!(seen, [1, 2], "the head, then its link cancelled");
    assert!(enters <= 4, "ring_enter_by(1) answered {enters} times in {:?}", start.elapsed());
    assert!(start.elapsed() >= Duration::from_millis(250), "the wait ended before the head did");
    let burnt = thread_cpu() - cpu;
    assert!(burnt < Duration::from_millis(100), "the wait spun: {burnt:?} of CPU in {:?}", start.elapsed());
    // The head's completion let the ring push its cancel again; the next enter submits it.
    os.ring_enter_by(&mut ring, 0, w.clock().now() + Duration::from_secs(1)).expect("ring_enter_by");
    assert!(os.ring_next(&mut ring).expect("ring_next").is_none());
    assert_eq!(os.ring_stats(&ring).expect("ring_stats").closing, 0, "the closing entry emptied");
}

/// A program completion posted before one of the ring's own still leaves the wait counting only
/// the program's: `ring_enter_by(2)` waits for the head as well as the nop.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_wait_never_counts_the_rings_own_completion_behind_the_programs() {
    let w = Host;
    let os = w.os();
    let mut ring = os.ring_setup(RingConfig { files: 4, ..small() }).expect("ring_setup");
    let quiet = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let f = os.ring_register(&mut ring, &quiet).expect("ring_register");
    let start = Instant::now();
    os.ring_push_chain(
        &mut ring,
        [
            RingOp::timeout(w.clock().now() + Duration::from_millis(300), Token(1)),
            RingOp::poll_add(&f, Interest::READABLE, Token(2)),
        ],
    )
    .map_err(|e| e.error)
    .expect("ring_push_chain");
    os.ring_push(&mut ring, RingOp::nop(Token(3))).map_err(|e| e.error).expect("ring_push");
    os.ring_unregister(&mut ring, f).expect("ring_unregister");
    let entered = os.ring_enter_by(&mut ring, 2, w.clock().now() + Duration::from_secs(2)).expect("ring_enter_by");
    let mut seen = Vec::new();
    while let Some(c) = os.ring_next(&mut ring).expect("ring_next") {
        seen.push(c.token().0);
    }
    assert!(entered.is_some(), "the deadline passed");
    assert!(
        seen.contains(&1),
        "ring_enter_by(2) answered with the program's nop and the ring's own cancel; seen {seen:?} at {:?}",
        start.elapsed()
    );
    for _ in 0..4 {
        os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_millis(50)).expect("ring_enter_by");
        while os.ring_next(&mut ring).expect("ring_next").is_some() {}
    }
}

/// A linked receive issued after its entry was unregistered is cancelled by the ring's repeated
/// cancel, so the entry empties.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_link_issued_after_the_unregister_is_cancelled_and_the_entry_empties() {
    let w = Host;
    let os = w.os();
    let mut ring = os.ring_setup(RingConfig { files: 4, ..small() }).expect("ring_setup");
    let go = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let head = os.ring_register(&mut ring, &go).expect("ring_register");
    let (mine, _theirs) = UnixStream::pair().expect("socketpair");
    let sock = os.ring_register(&mut ring, &mine.as_fd()).expect("ring_register");
    let group = os.ring_recv_group(&ring).expect("ring_recv_group");
    os.ring_push_chain(&mut ring, [RingOp::poll_add(&head, Interest::READABLE, Token(1)), RingOp::recv(&sock, group, Token(2))])
        .map_err(|e| e.error)
        .expect("ring_push_chain");
    os.ring_submit(&mut ring).expect("ring_submit");
    os.ring_unregister(&mut ring, sock).expect("ring_unregister");
    os.eventfd_write(&go, 1).expect("eventfd_write");
    let mut seen = Vec::new();
    for _ in 0..20 {
        os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_millis(50)).expect("ring_enter_by");
        while let Some(c) = os.ring_next(&mut ring).expect("ring_next") {
            seen.push(c.token().0);
        }
        if os.ring_stats(&ring).expect("ring_stats").closing == 0 {
            break;
        }
    }
    let closing = os.ring_stats(&ring).expect("ring_stats").closing;
    os.ring_unregister(&mut ring, head).expect("ring_unregister");
    assert_eq!(closing, 0, "the linked receive still holds the closing entry; seen {seen:?}");
    assert_eq!(seen, [1, 2]);
}

/// Two timeouts pushed together keep their own times: each operation has its own scratch.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn two_timeouts_pushed_together_keep_their_own_times() {
    let w = Host;
    let os = w.os();
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let start = Instant::now();
    os.ring_push(&mut ring, RingOp::timeout(w.clock().now() + Duration::from_millis(30), Token(1)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_push(&mut ring, RingOp::timeout(w.clock().now() + Duration::from_millis(600), Token(2)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(2)).expect("ring_enter_by");
    let first = os.ring_next(&mut ring).expect("ring_next").map(|c| c.token().0);
    let at = start.elapsed();
    assert_eq!(first, Some(1));
    assert!(at < Duration::from_millis(300), "the 30 ms timeout fired at {at:?}");
    os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(2)).expect("ring_enter_by");
    while os.ring_next(&mut ring).expect("ring_next").is_some() {}
}

/// A completion lent when the process forks, dropped in the child, changes nothing the parent
/// sees: the accepted socket it holds stays registered, and the parent sends through it.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_completion_dropped_in_a_forked_child_leaves_the_parents_fixed_file() {
    if !crate::alone() {
        return;
    }
    let w = Host;
    let os = w.os();
    let mut ring = os.ring_setup(RingConfig { files: 4, ..small() }).expect("ring_setup");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let at = listener.local_addr().expect("local_addr");
    let listening = os.ring_register(&mut ring, &listener.as_fd()).expect("ring_register");
    os.ring_push(&mut ring, RingOp::accept(&listening, Token(1))).map_err(|e| e.error).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    let mut peer = TcpStream::connect(at).expect("connect");
    os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(1)).expect("ring_enter_by");
    let mut c = os.ring_next(&mut ring).expect("ring_next").expect("the accept");
    // SAFETY: the child only drops the completion and exits with `_exit`, running no destructor
    // of the parent's state.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork");
    if pid == 0 {
        // The completion's drop, untaken, would unregister the accepted socket in the parent.
        drop(c);
        // SAFETY: ends the child at once.
        unsafe { libc::_exit(0) };
    }
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid);
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "the child failed: {status:#x}");
    let accepted = c.take_fixed_file().expect("the accepted socket");
    drop(c);
    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPX 4500P").expect("ring_fill");
    os.ring_push(&mut ring, RingOp::send(&accepted, s, Token(2))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(1)).expect("ring_enter_by");
    let sent = os.ring_next(&mut ring).expect("ring_next").map(|c| c.result().map_err(|e| e.raw_os_error()));
    assert_eq!(sent, Some(Ok(9)), "the parent's accepted socket was emptied by the child");
    let mut got = [0; 16];
    peer.set_read_timeout(Some(Duration::from_secs(1))).expect("set_read_timeout");
    let n = peer.read(&mut got).expect("read");
    assert_eq!(&got[..n], b"SPX 4500P");
    for f in [accepted, listening] {
        os.ring_unregister(&mut ring, f).expect("ring_unregister");
    }
}
