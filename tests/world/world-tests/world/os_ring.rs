//! Conformance of the completion ring's books: its setup, its slots lent, filled and given back,
//! its receive pools, its fixed-file table filled, emptied and reused, foreign claims refused,
//! and a forked child's refusal.

use core::{num::NonZeroUsize, ptr::NonNull};
use std::{
    io,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

use worldports::{EventfdFlags, Forked, Reach, RingConfig, RingOp, RingStats, Token, World, prelude::*};
use worldports_host::{Host, Kernel, Leaked, LibcRing, Linux, RawCall, SiteObserver, SystemClock, parts};

use crate::{alike, kernel::counted, net_messages::in_a_child};

/// A ring small enough that parallel tests stay well inside the locked-memory limit.
pub(crate) fn small() -> RingConfig {
    RingConfig {
        entries: 8,
        recv_slots: 2,
        send_slots: 3,
        slot_len: 4096,
        files: 2,
        big_entries: false,
        buffers: 0,
        drop_within: Duration::from_secs(1),
        sq_poll: None,
    }
}

/// An answer's error kind, or its value.
fn kind<T: core::fmt::Debug>(r: io::Result<T>) -> String {
    match r {
        Ok(v) => format!("{v:?}"),
        Err(e) => format!("{:?}", e.kind()),
    }
}

/// A ring's books through one life: slots lent until the send pool is empty, filled, clipped,
/// read back and given back; a second pool; the table filled to `ENFILE`, emptied and reused;
/// another ring's claims refused and handed back.
pub(crate) fn ring<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let mut out = Vec::new();
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let stats = |ring: &_| {
        let s: RingStats = os.ring_stats(ring).expect("ring_stats");
        format!("in flight {} lent {} closing {} stuck {}", s.in_flight, s.lent, s.closing, s.stuck_entries)
    };
    out.push(format!("made {}", stats(&ring)));
    let mut slots = Vec::new();
    while let Some(s) = os.ring_take_slot(&mut ring).expect("ring_take_slot") {
        slots.push(s);
    }
    out.push(format!("lent {} then none, {}", slots.len(), stats(&ring)));
    let mut s = slots.pop().expect("a slot");
    out.push(format!("filled {:?}", os.ring_fill(&mut ring, &mut s, b"SPXW 6000C")));
    out.push(format!("filled at 4090 {:?}", os.ring_fill_at(&mut ring, &mut s, 4090, b"0123456789")));
    out.push(format!("filled past the end {}", kind(os.ring_fill_at(&mut ring, &mut s, 4097, b"x"))));
    out.push(format!("too long {}", kind(os.ring_set_len(&mut ring, &mut s, 4097))));
    os.ring_set_len(&mut ring, &mut s, 4).expect("ring_set_len");
    let bytes = os.ring_slot_bytes_mut(&mut ring, &s).expect("ring_slot_bytes_mut");
    out.push(format!("bytes {} {:?}", bytes.len(), core::str::from_utf8(&bytes[..10]).ok()));
    bytes[0] = b'X';
    for s in slots.drain(..).chain([s]) {
        os.ring_give_back(&mut ring, s).expect("ring_give_back");
    }
    out.push(format!("given back {}", stats(&ring)));
    let again = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot again");
    os.ring_give_back(&mut ring, again).expect("ring_give_back");
    out.push(format!("recv group {:?}", os.ring_recv_group(&ring).is_ok()));
    out.push(format!("new group {:?}", os.ring_new_recv_group(&mut ring, 2).is_ok()));
    out.push(format!("empty group {}", kind(os.ring_new_recv_group(&mut ring, 0))));
    let fd = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let a = os.ring_register(&mut ring, &fd).expect("ring_register");
    let b = os.ring_register(&mut ring, &fd).expect("ring_register");
    out.push(format!("table full {:?}", os.ring_register(&mut ring, &fd).map_err(|e| e.raw_os_error())));
    os.ring_unregister(&mut ring, a).expect("ring_unregister");
    let c = os.ring_register(&mut ring, &fd).expect("an emptied entry is reused");
    let mut other = os.ring_setup(small()).expect("ring_setup");
    let foreign = os.ring_unregister(&mut other, c).expect_err("another ring's entry");
    out.push(format!("foreign entry {:?}", foreign.error.kind()));
    os.ring_unregister(&mut ring, foreign.value).expect("handed back, then unregistered");
    os.ring_unregister(&mut ring, b).expect("ring_unregister");
    let s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    let foreign = os.ring_give_back(&mut other, s).expect_err("another ring's slot");
    out.push(format!("foreign slot {:?}", foreign.error.kind()));
    os.ring_give_back(&mut ring, foreign.value).expect("handed back, then given back");
    out.push(format!("end {}", stats(&ring)));
    out
}

/// Doors: `os.ring_setup`, `os.ring_register`, `os.ring_unregister`, `os.ring_recv_group`,
/// `os.ring_new_recv_group`, `os.ring_take_slot`, `os.ring_fill`, `os.ring_fill_at`,
/// `os.ring_set_len`, `os.ring_slot_bytes_mut`, `os.ring_give_back`, `os.ring_stats`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn rings_answer_alike() {
    let host = ring(&Host);
    assert_eq!(
        host,
        [
            "made in flight 0 lent 0 closing 0 stuck 0",
            "lent 3 then none, in flight 0 lent 3 closing 0 stuck 0",
            "filled Ok(10)",
            "filled at 4090 Ok(6)",
            "filled past the end InvalidInput",
            "too long InvalidInput",
            "bytes 4096 Some(\"SPXW 6000C\")",
            "given back in flight 0 lent 0 closing 0 stuck 0",
            "recv group true",
            "new group true",
            "empty group InvalidInput",
            "table full Err(Some(23))",
            "foreign entry InvalidInput",
            "foreign slot InvalidInput",
            "end in flight 0 lent 0 closing 0 stuck 0",
        ]
    );
    alike(&host, &ring(&parts! {}));
    alike(&host, &ring(&counted()));
}

/// A ring the parent made, for [`a_forked_child_is_refused_the_parents_ring`].
static PARENTS: OnceLock<Mutex<LibcRing>> = OnceLock::new();

/// In a forked child each call on the parent's ring answers `Forked`, a claim handed to one is
/// handed back, and the ring's drop does nothing; the parent's ring still answers after.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_forked_child_is_refused_the_parents_ring() {
    if !crate::alone() {
        return;
    }
    let os = Host.os();
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let lent = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_give_back(&mut ring, lent).expect("ring_give_back");
    assert!(PARENTS.set(Mutex::new(ring)).is_ok());
    assert!(in_a_child(|| {
        let os = Host.os();
        let mut ring = PARENTS.get().expect("the parent's").lock().expect("not poisoned");
        let forked = |e: &io::Error| e.get_ref().is_some_and(|i| i.is::<Forked>());
        let taken = os.ring_take_slot(&mut ring).is_err_and(|e| forked(&e));
        let stats = os.ring_stats(&ring).is_err_and(|e| forked(&e));
        let setup_ok = os.ring_setup(small()).is_ok();
        taken && stats && setup_ok
    }));
    let mut ring = PARENTS.get().expect("set").lock().expect("not poisoned");
    let s = os.ring_take_slot(&mut ring).expect("the parent's ring still answers").expect("a slot");
    os.ring_give_back(&mut ring, s).expect("ring_give_back");
}

/// A child whose check fails makes the fork test fail.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_failing_child_fails_the_ring_fork_test() {
    if !crate::alone() {
        return;
    }
    assert!(!in_a_child(|| Host.os().ring_setup(RingConfig { entries: 0, ..small() }).is_ok()));
}

/// A kernel that stops admitting `io_uring_enter` when told, and records the ring's unmaps and
/// what it is told is kept.
#[derive(Clone, Default)]
struct Draining {
    enter_refused: Arc<AtomicBool>,
    unmaps: Arc<AtomicU32>,
    kept: Arc<Mutex<Vec<u32>>>,
}
impl SiteObserver for Draining {}
// SAFETY: every call made is the real one (`Linux`'s); this kernel only refuses waits, counts and
// records.
unsafe impl Kernel for Draining {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        call != RawCall::IoUringEnter || !self.enter_refused.load(Relaxed)
    }
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        self.unmaps.fetch_add(1, Relaxed);
        // SAFETY: the caller's contract, passed on.
        unsafe { Linux.munmap(addr, len) }
    }
    fn leak(&self, resource: Leaked<'_>) {
        if let Leaked::Ring { in_flight, .. } = resource {
            self.kept.lock().unwrap_or_else(PoisonError::into_inner).push(in_flight);
        }
    }
}

/// Drops a ring with a receive armed on a quiet socket, over `k`: the unmaps its drop made and
/// what it reported kept.
fn dropped_with_a_receive(k: &Draining, refuse_the_drain: bool) -> (u32, Vec<u32>) {
    let w: Host<SystemClock, Draining> = Host::with_kernel(k.clone());
    let os = w.os();
    let (mine, _theirs) = UnixStream::pair().expect("socketpair");
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let sock = os.ring_register(&mut ring, &mine.as_fd()).expect("ring_register");
    let group = os.ring_recv_group(&ring).expect("ring_recv_group");
    os.ring_push(&mut ring, RingOp::recv_multishot(&sock, group, Token(1))).map_err(|e| e.error).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    assert_eq!(os.ring_stats(&ring).expect("ring_stats").in_flight, 1);
    // The claim outlives the ring: it is the program's, and only its drop is checked.
    core::mem::forget(sock);
    k.enter_refused.store(refuse_the_drain, Relaxed);
    let before = k.unmaps.load(Relaxed);
    drop(ring);
    (k.unmaps.load(Relaxed) - before, k.kept.lock().unwrap_or_else(PoisonError::into_inner).clone())
}

/// A ring dropped with a receive in flight drains it, cancelled, before it unmaps a slot; when it
/// cannot wait for the kernel, it unmaps nothing and reports the ring kept, its operation still in
/// flight. No slot is freed while the kernel could still write it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_ring_dropped_with_a_receive_in_flight_drains_or_is_kept() {
    let (unmaps, kept) = dropped_with_a_receive(&Draining::default(), false);
    assert!(unmaps > 0, "a drained ring unmaps its memory");
    assert!(kept.is_empty(), "a drained ring is not kept: {kept:?}");
    let (unmaps, kept) = dropped_with_a_receive(&Draining::default(), true);
    assert_eq!(unmaps, 0, "a ring whose operation may still write a slot unmaps nothing");
    assert_eq!(kept, [1], "and is reported kept, its receive in flight");
}

/// A single-issuer ring sent to another thread against its type.
struct Sent<R>(R);

impl<R> Sent<R> {
    /// Drops the ring. A method, so that a closure calling it captures the whole wrapper.
    fn dropped(self) {
        drop(self.0);
    }
}

// SAFETY: the one thread it goes to only drops it, while the maker waits; the ring's drop off its
// maker's thread enters nothing, the rule under test.
unsafe impl<R> Send for Sent<R> {}

/// A single-issuer ring dropped on a thread other than its maker's cannot enter itself to drain:
/// idle, it is released (its memory unmapped); with a receive in flight it unmaps nothing and is
/// reported kept, for good.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_single_issuer_ring_dropped_elsewhere_is_released_idle_or_kept_busy() {
    for busy in [false, true] {
        let k = Draining::default();
        let w: Host<SystemClock, Draining> = Host::with_kernel(k.clone());
        let os = w.os();
        let (mine, _theirs) = UnixStream::pair().expect("socketpair");
        let mut ring = os.ring_setup_single_issuer(small()).expect("ring_setup_single_issuer");
        if busy {
            let sock = os.ring_register(&mut ring, &mine.as_fd()).expect("ring_register");
            let group = os.ring_recv_group(&ring).expect("ring_recv_group");
            os.ring_push(&mut ring, RingOp::recv_multishot(&sock, group, Token(1))).map_err(|e| e.error).expect("ring_push");
            os.ring_submit(&mut ring).expect("ring_submit");
            core::mem::forget(sock);
        }
        let before = k.unmaps.load(Relaxed);
        let sent = Sent(ring);
        std::thread::spawn(move || sent.dropped()).join().expect("the dropping thread");
        let (unmaps, kept) = (k.unmaps.load(Relaxed) - before, k.kept.lock().unwrap_or_else(PoisonError::into_inner).clone());
        if busy {
            assert_eq!((unmaps, kept), (0, vec![1]), "busy: nothing unmapped, kept with its receive");
        } else {
            assert!(unmaps > 0 && kept.is_empty(), "idle: released, not kept ({unmaps} unmaps, {kept:?})");
        }
    }
}

/// A ring the parent made, for [`a_forked_child_is_refused_the_parents_operations`].
static OPERATING: OnceLock<Mutex<LibcRing>> = OnceLock::new();

/// In a forked child the operation calls on the parent's ring answer `Forked`, a pushed operation
/// handed back.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_forked_child_is_refused_the_parents_operations() {
    if !crate::alone() {
        return;
    }
    let os = Host.os();
    assert!(OPERATING.set(Mutex::new(os.ring_setup(small()).expect("ring_setup"))).is_ok());
    assert!(in_a_child(|| {
        let os = Host.os();
        let mut ring = OPERATING.get().expect("the parent's").lock().expect("not poisoned");
        let forked = |e: &io::Error| e.get_ref().is_some_and(|i| i.is::<Forked>());
        let pushed = os.ring_push(&mut ring, RingOp::nop(Token(1))).is_err_and(|e| forked(&e.error) && e.value.token() == Token(1));
        let chained = os.ring_push_chain(&mut ring, [RingOp::nop(Token(2))]).is_err_and(|e| forked(&e.error));
        let submitted = os.ring_submit(&mut ring).is_err_and(|e| forked(&e));
        let entered = os.ring_enter_by(&mut ring, 0, Host.clock().now()).is_err_and(|e| forked(&e));
        let next = os.ring_next(&mut ring).is_err_and(|e| forked(&e));
        pushed && chained && submitted && entered && next
    }));
    let mut ring = OPERATING.get().expect("set").lock().expect("not poisoned");
    os.ring_push(&mut ring, RingOp::nop(Token(3))).map_err(|e| e.error).expect("the parent's ring still answers");
    os.ring_enter_by(&mut ring, 1, Host.clock().now() + Duration::from_secs(1)).expect("ring_enter_by");
    let c = os.ring_next(&mut ring).expect("ring_next").expect("the nop");
    assert_eq!(c.token(), Token(3));
}
