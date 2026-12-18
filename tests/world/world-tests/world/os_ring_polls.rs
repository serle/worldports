//! A ring with a submission thread, asleep and awake, and a polled ring's bounds, on the real
//! kernel.

use std::{fs::File, io, mem, thread, time::Duration};

use worldports::{Clock, Completion, PolledRefusal, RingConfig, RingIssuer, RingOp, SqPoll, Token, World, prelude::*};
use worldports_host::{Host, Kernel, LibcRing, Linux, SystemClock};

use crate::os_ring::small;

/// The tokens of the completions posted, once `want` are.
fn tokens<I: RingIssuer>(ring: &mut LibcRing<Linux, I>, want: u32) -> Vec<u64> {
    let (os, by) = (Host.os(), Host.clock().now() + Duration::from_secs(10));
    assert!(os.ring_enter_by(ring, want, by).expect("ring_enter_by").is_some(), "{want} completions by the deadline");
    let mut out = Vec::new();
    while let Some(c) = os.ring_next(ring).expect("ring_next") {
        assert_eq!(c.result().expect("a no-op"), 0);
        out.push(c.token().0);
    }
    out
}

/// A small ring whose submission thread sleeps after a millisecond.
fn drowsy() -> RingConfig {
    RingConfig {
        sq_poll: Some(SqPoll {
            idle: Duration::from_millis(1),
            cpu: None,
        }),
        ..small()
    }
}

/// Doors: `os.ring_submit`, `os.ring_enter_by`, on a ring whose submission thread has gone to
/// sleep: each wakes it, and the entry pushed completes.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_sleeping_submission_thread_is_woken() {
    let os = Host.os();
    let mut ring = os.ring_setup(drowsy()).expect("ring_setup");
    for round in 0..5 {
        thread::sleep(Duration::from_millis(20));
        os.ring_push(&mut ring, RingOp::nop(Token(round))).expect("ring_push");
        // Every other round leaves the waking to the wait.
        if round % 2 == 0 {
            assert!(os.ring_submit(&mut ring).expect("ring_submit") <= 1);
        }
        assert_eq!(tokens(&mut ring, 1), [round]);
    }
    // A wait with nothing to come ends at its deadline, with the thread asleep or not.
    let by = Host.clock().now() + Duration::from_millis(20);
    assert_eq!(os.ring_enter_by(&mut ring, 1, by).expect("ring_enter_by"), None);
    assert!(Host.clock().now() >= by);
}

/// Door: `os.ring_push_or_submit` on a ring with a submission thread: it waits for the thread to
/// free an entry, so no push is refused while the books have room.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_full_queue_is_drained_by_the_submission_thread() {
    let os = Host.os();
    let mut ring = os.ring_setup(drowsy()).expect("ring_setup");
    let mut next = 0;
    for _ in 0..200 {
        // The books hold as many operations as the completion queue: twice the queue's 8.
        for token in next..next + 16 {
            os.ring_push_or_submit(&mut ring, RingOp::nop(Token(token))).expect("a push that waits for room");
        }
        assert_eq!(tokens(&mut ring, 16), (next..next + 16).collect::<Vec<_>>());
        next += 16;
    }
}

/// Doors: `os.ring_setup_polled`, `os.ring_register`, `os.ring_push`: a wait on a polled ring ends
/// at its deadline, with a submission thread or without; a device with no poll queues and a
/// directory are refused, and an operation it cannot poll for is handed back.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_polled_ring_keeps_its_deadline_and_refuses_what_it_cannot_poll() {
    let why = |e: &io::Error| e.get_ref().and_then(|e| e.downcast_ref::<PolledRefusal>()).copied();
    let os = Host.os();
    for cfg in [small(), drowsy()] {
        let mut ring = os.ring_setup_polled(cfg).expect("ring_setup_polled");
        os.ring_push(&mut ring, RingOp::nop(Token(7))).expect("ring_push");
        assert_eq!(tokens(&mut ring, 1), [7]);
        let by = Host.clock().now() + Duration::from_millis(20);
        assert_eq!(os.ring_enter_by(&mut ring, 1, by).expect("ring_enter_by"), None);
        let after = Host.clock().now();
        assert!(after >= by && after.saturating_since(by) < Duration::from_secs(5), "ended at its deadline");
        for path in ["/dev/zero", "/"] {
            let file = File::open(path).expect(path);
            let refused = os.ring_register(&mut ring, &file).map(mem::forget).expect_err(path);
            assert_eq!((refused.kind(), why(&refused)), (io::ErrorKind::Unsupported, Some(PolledRefusal::NoPollQueues)), "{path}");
        }
        let refused = os.ring_push(&mut ring, RingOp::cancel(Token(7), Token(8))).expect_err("a cancel");
        assert_eq!((why(&refused.error), refused.value.token()), (Some(PolledRefusal::Operation), Token(8)));
    }
}

/// A polled ring's look for a drive's poll queues: what
/// [`every_call`](crate::kernel::every_call) makes.
pub(crate) fn looks<K: Kernel + Default>(w: &Host<SystemClock, K>) {
    let mut ring = w.os().ring_setup_polled(small()).expect("ring_setup_polled");
    let zero = File::open("/dev/zero").expect("/dev/zero");
    assert!(w.os().ring_register(&mut ring, &zero).map(mem::forget).is_err(), "/dev/zero has no poll queues");
}
