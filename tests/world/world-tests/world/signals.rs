//! Conformance of the signals part: subscriptions and their deliveries, the sends, the mask, the
//! actions, and the refusals, on `Host` and on `parts! {}`.

mod fork;
mod refusals;

use std::{
    io::{self, ErrorKind},
    num::NonZeroU32,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

use worldports::Reach;
use worldports::{
    AltStack, Command, Disposition, Event, Interest, MaskHow, Processes, SigAction, SigActionFlags, SigHandler, Signal, SignalSet, Signals, StatusFlag, Timestamp, Token, World, prelude::*,
};
use worldports_host::{Host, Kernel, LibcSignals, Linux, Parts, RawCall, SiteObserver, SystemClock, parts};

use crate::{alone, net::soon};

/// The real-time signal `RTMIN+n`: each case takes its own, so cases sharing a process never see
/// each other's deliveries.
fn rt(n: i32) -> Signal {
    Signal::from_raw(34 + n)
}

/// A deadline 30 ms from now, for an answer that must be `None`.
fn shortly<W: World>(w: &W) -> Timestamp {
    w.clock().now() + Duration::from_millis(30)
}

/// The answer of `recv` as the cases compare it: whether a count came.
fn got(answer: io::Result<Option<NonZeroU32>>) -> String {
    match answer {
        Ok(Some(_)) => "some".to_owned(),
        Ok(None) => "none".to_owned(),
        Err(e) => format!("{:?}", e.kind()),
    }
}

/// A subscription is readable once the program signals itself, and a take empties it.
///
/// Doors: `signals.subscribe`, `signals.raise`, `signals.recv_by`, `signals.recv`.
fn subscribe_and_raise<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let s = w.signals();
    let sub = s.subscribe(sig).expect("subscribe");
    s.raise(sig).expect("raise");
    vec![
        format!("after raise {}", got(s.recv_by(&sub, soon(w)))),
        format!("taken {}", got(s.recv(&sub))),
        format!("disposition {:?}", s.disposition(sig)),
    ]
}

/// With no delivery, `recv` answers at once and `recv_by` at its deadline.
///
/// Doors: `signals.recv`, `signals.recv_by`.
fn recv_nothing_yet<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let s = w.signals();
    let sub = s.subscribe(sig).expect("subscribe");
    let start = Instant::now();
    let first = got(s.recv(&sub));
    let at_once = start.elapsed() < Duration::from_millis(20);
    let by = got(s.recv_by(&sub, shortly(w)));
    vec![
        format!("recv {first} at once {at_once}"),
        format!("recv_by {by} after {}", start.elapsed() >= Duration::from_millis(25)),
    ]
}

/// A subscription in a poller wakes its wait; after the take the poller reports nothing.
///
/// Doors: `signals.subscribe`, `os.poller_add`, `os.poller_wait_by`, `signals.recv`.
fn signals_poller_first<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let (s, os) = (w.signals(), w.os());
    let sub = s.subscribe(sig).expect("subscribe");
    let p = os.poller_create().expect("poller_create");
    os.poller_add(&p, &sub, Interest::READABLE, Token(1)).expect("poller_add");
    let mut events = [Event::EMPTY; 4];
    s.raise(sig).expect("raise");
    let woke = os
        .poller_wait_by(&p, &mut events, soon(w))
        .expect("poller_wait_by")
        .map(|e| e.iter().map(|e| e.token().0).collect::<Vec<_>>());
    let taken = got(s.recv(&sub));
    let after = os.poller_wait(&p, &mut events).expect("poller_wait").map(<[Event]>::len);
    vec![format!("woke {woke:?}"), format!("taken {taken}"), format!("after {after:?}")]
}

/// Every subscription to a signal sees every delivery, and one to another signal sees none.
///
/// Doors: `signals.subscribe`, `signals.raise`.
fn every_subscription<W: World>(w: &W, sig: Signal, other: Signal) -> Vec<String> {
    let s = w.signals();
    let (a, b, c) = (s.subscribe(sig).expect("a"), s.subscribe(sig).expect("b"), s.subscribe(other).expect("c"));
    s.raise(sig).expect("raise");
    vec![
        format!("a {}", got(s.recv_by(&a, soon(w)))),
        format!("b {}", got(s.recv_by(&b, soon(w)))),
        format!("other {}", got(s.recv_by(&c, shortly(w)))),
    ]
}

/// Two deliveries before a take are taken at once: at least one, then nothing.
///
/// Doors: `signals.recv`.
fn signals_coalesce<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let s = w.signals();
    let sub = s.subscribe(sig).expect("subscribe");
    s.raise(sig).expect("raise");
    s.raise(sig).expect("raise");
    vec![format!("first {}", got(s.recv_by(&sub, soon(w)))), format!("then {}", got(s.recv(&sub)))]
}

/// What `subscribe`, `ignore` and `disposition` refuse.
///
/// Doors: `signals.subscribe`, `signals.ignore`, `signals.disposition`.
fn refused_signals<W: World>(w: &W) -> Vec<String> {
    let s = w.signals();
    let kind = |r: io::Result<()>| format!("{:?}", r.map_err(|e| e.kind()));
    vec![
        format!("KILL {}", kind(s.subscribe(Signal::KILL).map(drop))),
        format!("STOP {}", kind(s.subscribe(Signal::STOP).map(drop))),
        format!("SEGV {}", kind(s.subscribe(Signal::SEGV).map(drop))),
        format!("33 {}", kind(s.subscribe(Signal::from_raw(33)).map(drop))),
        format!("0 {}", kind(s.disposition(Signal::from_raw(0)).map(drop))),
        format!("ignore KILL {}", kind(s.ignore(Signal::KILL))),
    ]
}

/// A subscribed signal refuses `ignore` and `sigaction`, and still wakes; a signal with the
/// program's own handler refuses `subscribe`.
///
/// Doors: `signals.ignore`, `signals.sigaction`, `signals.subscribe`.
fn foreign_handler<W: World>(w: &W, sig: Signal, own: Signal) -> Vec<String> {
    extern "C" fn noted(_: i32) {}
    let s = w.signals();
    let sub = s.subscribe(sig).expect("subscribe");
    let ignored = s.ignore(sig).map_err(|e| e.kind());
    // SAFETY: `noted` does nothing, so it is sound at any instruction.
    let replaced = unsafe { s.sigaction(sig, SigAction::new(SigHandler::Handler(noted))) }.map(drop).map_err(|e| e.kind());
    s.raise(sig).expect("raise");
    let still = got(s.recv_by(&sub, soon(w)));
    // SAFETY: as above.
    let before = unsafe { s.sigaction(own, SigAction::new(SigHandler::Handler(noted))) }.map(|a| matches!(a.handler, SigHandler::Default));
    let taken = s.subscribe(own).map(drop).map_err(|e| e.kind());
    let handled = s.disposition(own);
    vec![
        format!("ignore {ignored:?}"),
        format!("sigaction {replaced:?}"),
        format!("still {still}"),
        format!("own before default {before:?}"),
        format!("subscribe over own {taken:?}"),
        format!("disposition {handled:?}"),
    ]
}

/// Every plain receive answers at once on a subscription whose eventfd was made blocking.
///
/// Doors: `signals.recv`, `os.fcntl_setfl`.
fn blocking_descriptor<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let (s, os) = (w.signals(), w.os());
    let sub = s.subscribe(sig).expect("subscribe");
    os.fcntl_setfl(&sub, StatusFlag::NonBlock, false).expect("fcntl_setfl");
    let start = Instant::now();
    let empty = got(s.recv(&sub));
    vec![format!("blocking recv {empty} at once {}", start.elapsed() < Duration::from_secs(1))]
}

/// The sends: a null signal to itself by every route, and a child ended by its pidfd.
///
/// Doors: `signals.kill`, `signals.killpg`, `signals.tgkill`, `signals.pidfd_send_signal`.
fn sends<W: World>(w: &W) -> Vec<String> {
    let (s, os, p) = (w.signals(), w.os(), w.processes());
    let null = Signal::from_raw(0);
    let sleep = Command {
        args: vec!["30".into()],
        ..Command::new("sleep")
    };
    let (child, _) = p.spawn(&sleep, &[]).expect("spawn");
    let sent = s.pidfd_send_signal(&child, Signal::TERM).map_err(|e| e.kind());
    vec![
        format!("kill {:?}", s.kill(os.getpid(), null).map_err(|e| e.kind())),
        format!("killpg {:?}", s.killpg(os.getpgrp(), null).map_err(|e| e.kind())),
        format!("tgkill {:?}", s.tgkill(os.gettid(), null).map_err(|e| e.kind())),
        format!("pidfd {sent:?}"),
        format!("ended {:?}", p.wait_by(&child, soon(w))),
        format!("gone {:?}", s.pidfd_send_signal(&child, Signal::TERM).map_err(|e| e.raw_os_error())),
    ]
}

/// The calling thread's mask: blocking answers the mask before, and a set read back.
///
/// Doors: `signals.pthread_sigmask`.
fn masks<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let s = w.signals();
    let before = s.pthread_sigmask(MaskHow::Block, SignalSet::EMPTY.with(sig)).expect("block");
    let during = s.pthread_sigmask(MaskHow::Set, before).expect("restore");
    vec![format!("blocked {}", during.contains(sig)), format!("was {}", before.contains(sig))]
}

/// A thread that blocks the signal still sees its subscription wake: another thread takes it.
///
/// Doors: `signals.pthread_sigmask`, `signals.subscribe`, `signals.kill`.
fn blocked_thread<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let s = w.signals();
    let sub = s.subscribe(sig).expect("subscribe");
    let before = s.pthread_sigmask(MaskHow::Block, SignalSet::EMPTY.with(sig)).expect("block");
    let (w2, pid) = (w.clone(), w.os().getpid());
    let stop = Arc::new(Barrier::new(2));
    let other = {
        let stop = Arc::clone(&stop);
        thread::spawn(move || {
            w2.signals().kill(pid, sig).expect("kill");
            stop.wait();
        })
    };
    let woke = got(s.recv_by(&sub, soon(w)));
    stop.wait();
    other.join().expect("the sender");
    s.pthread_sigmask(MaskHow::Set, before).expect("restore");
    vec![format!("woke {woke}")]
}

/// Two threads each sent the signal at once, round after round: every subscription to it wakes
/// each round, and one to another signal never does.
///
/// Doors: `signals.subscribe`, `signals.tgkill`.
fn concurrent_handlers<W: World>(w: &W, sig: Signal, other: Signal) -> Vec<String> {
    let s = w.signals();
    let (a, b, c) = (s.subscribe(sig).expect("a"), s.subscribe(sig).expect("b"), s.subscribe(other).expect("c"));
    let mut missed = 0;
    for _ in 0..50 {
        let go = Arc::new(Barrier::new(2));
        let senders: Vec<_> = (0..2)
            .map(|_| {
                let (w2, go) = (w.clone(), Arc::clone(&go));
                thread::spawn(move || {
                    let me = w2.os().gettid();
                    go.wait();
                    w2.signals().tgkill(me, sig).expect("tgkill");
                })
            })
            .collect();
        for t in senders {
            t.join().expect("a sender");
        }
        missed += usize::from(s.recv_by(&a, soon(w)).expect("a").is_none()) + usize::from(s.recv_by(&b, soon(w)).expect("b").is_none());
    }
    vec![format!("missed {missed}"), format!("other {}", got(s.recv(&c)))]
}

/// With the last subscription dropped, a delivery is dropped: the process goes on.
///
/// Doors: `signals.subscribe`.
fn dropped_after_last_subscription<W: World>(w: &W, sig: Signal) -> Vec<String> {
    let s = w.signals();
    drop(s.subscribe(sig).expect("subscribe"));
    s.raise(sig).expect("raise");
    let later = s.subscribe(sig).expect("subscribe again");
    vec![format!("survived, then {}", got(s.recv_by(&later, shortly(w)))), format!("{:?}", s.disposition(sig))]
}

/// The calls' answers on `Host` and on `parts! {}`, alike.
fn both(case: impl Fn(&Host) -> Vec<String>, parts_case: impl Fn(&Parts) -> Vec<String>) -> Vec<String> {
    let host = case(&Host);
    let parts = parts_case(&parts! {});
    crate::alike(&host, &parts);
    host
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn subscribe_and_raise_answers_at_least_one() {
    let out = both(|w| subscribe_and_raise(w, rt(1)), |w| subscribe_and_raise(w, rt(1)));
    assert_eq!(out, ["after raise some", "taken none", "disposition Ok(Subscribed)"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn recv_with_nothing_yet_answers_none() {
    let out = both(|w| recv_nothing_yet(w, rt(2)), |w| recv_nothing_yet(w, rt(2)));
    assert_eq!(out, ["recv none at once true", "recv_by none after true"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_subscription_wakes_a_poller_until_taken() {
    let out = both(|w| signals_poller_first(w, rt(3)), |w| signals_poller_first(w, rt(3)));
    assert_eq!(out, ["woke Some([1])", "taken some", "after None"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn every_subscription_sees_every_delivery_and_no_other() {
    let out = both(|w| every_subscription(w, rt(4), rt(5)), |w| every_subscription(w, rt(4), rt(5)));
    assert_eq!(out, ["a some", "b some", "other none"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn deliveries_before_a_take_are_taken_at_once() {
    let out = both(|w| signals_coalesce(w, Signal::USR1), |w| signals_coalesce(w, Signal::USR1));
    assert_eq!(out, ["first some", "then none"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn uncatchable_and_kept_signals_are_refused() {
    let out = both(refused_signals, refused_signals);
    assert_eq!(
        out,
        [
            "KILL Err(InvalidInput)",
            "STOP Err(InvalidInput)",
            "SEGV Err(InvalidInput)",
            "33 Err(InvalidInput)",
            "0 Err(InvalidInput)",
            "ignore KILL Err(InvalidInput)"
        ]
    );
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_subscribed_signal_and_a_handled_one_refuse_each_other() {
    assert_eq!(
        foreign_handler(&Host, rt(6), rt(7)),
        [
            "ignore Err(AlreadyExists)",
            "sigaction Err(AlreadyExists)",
            "still some",
            "own before default Ok(true)",
            "subscribe over own Err(AlreadyExists)",
            "disposition Ok(Handled)"
        ]
    );
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_recv_on_a_blocking_eventfd_answers_at_once() {
    let out = both(|w| blocking_descriptor(w, rt(8)), |w| blocking_descriptor(w, rt(8)));
    assert_eq!(out, ["blocking recv none at once true"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals and a child")]
fn every_send_reaches_its_target() {
    let out = both(sends, sends);
    assert_eq!(
        out,
        [
            "kill Ok(())",
            "killpg Ok(())",
            "tgkill Ok(())",
            "pidfd Ok(())",
            "ended Ok(Some(Signalled(Signal(15))))",
            "gone Err(Some(3))"
        ]
    );
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_mask_change_answers_the_mask_before() {
    let out = both(|w| masks(w, rt(9)), |w| masks(w, rt(9)));
    assert_eq!(out, ["blocked true", "was false"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_subscription_wakes_while_its_thread_blocks_the_signal() {
    let out = both(|w| blocked_thread(w, rt(10)), |w| blocked_thread(w, rt(10)));
    assert_eq!(out, ["woke some"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn handlers_on_two_threads_at_once_lose_no_wake() {
    let out = both(|w| concurrent_handlers(w, rt(11), rt(12)), |w| concurrent_handlers(w, rt(11), rt(12)));
    assert_eq!(out, ["missed 0", "other none"]);
}

#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_signal_with_no_subscription_left_is_dropped() {
    let out = both(|w| dropped_after_last_subscription(w, rt(13)), |w| dropped_after_last_subscription(w, rt(13)));
    assert_eq!(out, ["survived, then none", "Ok(Subscribed)"]);
}

/// A subscription made while another thread raises the signal in a tight loop sees a delivery
/// once its claim is done.
///
/// Doors: `signals.subscribe`.
#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_subscription_made_under_fire_sees_the_next_delivery() {
    let sig = rt(14);
    let s = Host.signals();
    let first = s.subscribe(sig).expect("installs the handler");
    let stop = Arc::new(AtomicBool::new(false));
    let firing = {
        let stop = Arc::clone(&stop);
        thread::spawn(move || {
            while !stop.load(Relaxed) {
                Host.signals().kill(Host.os().getpid(), sig).expect("kill");
            }
        })
    };
    for _ in 0..100 {
        let sub = s.subscribe(sig).expect("subscribe");
        assert!(s.recv_by(&sub, soon(&Host)).expect("recv_by").is_some(), "a claim under fire missed every delivery");
    }
    stop.store(true, Relaxed);
    firing.join().expect("the sender");
    drop(first);
}

/// Two threads subscribing at once to one signal, again and again: one delivery after each pair
/// wakes both.
///
/// Doors: `signals.subscribe`.
#[test]
#[cfg_attr(miri, ignore = "signals")]
fn two_subscribers_racing_both_wake() {
    let sig = rt(15);
    for _ in 0..100 {
        let go = Arc::new(Barrier::new(2));
        let racing: Vec<_> = (0..2)
            .map(|_| {
                let go = Arc::clone(&go);
                thread::spawn(move || {
                    go.wait();
                    Host.signals().subscribe(sig).expect("subscribe")
                })
            })
            .collect();
        let pair: Vec<_> = racing.into_iter().map(|t| t.join().expect("a subscriber")).collect();
        Host.signals().raise(sig).expect("raise");
        for sub in &pair {
            assert!(
                Host.signals().recv_by(sub, soon(&Host)).expect("recv_by").is_some(),
                "a subscriber of a racing pair missed the delivery"
            );
        }
    }
}

/// With every slot claimed, one more subscription answers `QuotaExceeded`, and a freed slot
/// serves again.
#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_full_table_refuses_one_more() {
    if !alone() {
        return;
    }
    let s = Host.signals();
    let held: Vec<_> = (0..64).map(|_| s.subscribe(rt(16)).expect("a slot")).collect();
    assert_eq!(s.subscribe(rt(16)).map(drop).map_err(|e| e.kind()), Err(ErrorKind::QuotaExceeded));
    drop(held);
    s.subscribe(rt(16)).expect("a freed slot");
}

/// A kernel that admits a real `sigaction` and simulates `eventfd2` (or the reverse).
#[derive(Clone, Default)]
struct Mixed<const REAL_ACTION: bool>;

impl<const REAL_ACTION: bool> SiteObserver for Mixed<REAL_ACTION> {}
// SAFETY: every call is `Linux`'s, or refused by `admits_real` before it is made.
unsafe impl<const REAL_ACTION: bool> Kernel for Mixed<REAL_ACTION> {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        match call {
            RawCall::Sigaction => REAL_ACTION,
            RawCall::Eventfd2 => !REAL_ACTION,
            _ => true,
        }
    }
}

/// Over a kernel that admits `sigaction` and `eventfd2` unlike, `subscribe` answers
/// `Unsupported` and installs no handler.
///
/// Doors: `signals.subscribe`.
#[test]
#[cfg_attr(miri, ignore = "signals")]
fn a_kernel_that_admits_the_action_and_the_eventfd_unlike_is_refused() {
    let sig = rt(17);
    let real_action = LibcSignals::with_kernel(SystemClock, Mixed::<true>);
    assert_eq!(real_action.subscribe(sig).map(drop).map_err(|e| e.kind()), Err(ErrorKind::Unsupported));
    let real_eventfd = LibcSignals::with_kernel(SystemClock, Mixed::<false>);
    assert_eq!(real_eventfd.subscribe(sig).map(drop).map_err(|e| e.kind()), Err(ErrorKind::Unsupported));
    assert_eq!(LibcSignals::with_kernel(SystemClock, Linux).disposition(sig).expect("disposition"), Disposition::Default);
}

/// An alternate stack installed for the calling thread runs an `ONSTACK` handler.
///
/// Doors: `signals.sigaltstack`, `signals.sigaction`.
#[test]
#[cfg_attr(miri, ignore = "signals")]
fn an_alternate_stack_is_installed() {
    let s = Host.signals();
    let stack: &'static mut [u8] = Box::leak(vec![0u8; 256 * 1024].into_boxed_slice());
    // SAFETY: the stack is leaked, so live for the process, and used for nothing else.
    unsafe { s.sigaltstack(Some(AltStack::new(stack))) }.expect("sigaltstack");
    extern "C" fn noted(_: i32) {}
    let on_stack = SigAction {
        flags: SigActionFlags::ONSTACK,
        ..SigAction::new(SigHandler::Handler(noted))
    };
    // SAFETY: `noted` does nothing; its stack is live for the process.
    unsafe { s.sigaction(rt(18), on_stack) }.expect("sigaction");
    s.raise(rt(18)).expect("raise");
    // SAFETY: the default runs no handler.
    let back = unsafe { s.sigaction(rt(18), SigAction::new(SigHandler::Default)) }.expect("restore");
    assert!(back.flags.contains(SigActionFlags::ONSTACK));
    let too_small: &'static mut [u8] = Box::leak(vec![0u8; 64].into_boxed_slice());
    // SAFETY: refused below `MINSIGSTKSZ`, so never installed.
    let refused = unsafe { s.sigaltstack(Some(AltStack::new(too_small))) };
    assert_eq!(refused.map_err(|e| e.raw_os_error()), Err(Some(libc::ENOMEM)));
}

/// Every call of the part, once, for the kernel tests' table of raw calls: what each answers
/// does not matter, only that it is made.
pub(crate) fn calls<K: Kernel + Default>(w: &Host<SystemClock, K>) {
    let (s, os) = (w.signals(), w.os());
    let sig = rt(20);
    let null = Signal::from_raw(0);
    if let Ok(sub) = s.subscribe(sig) {
        let _ = s.raise(sig);
        let _ = s.recv(&sub);
        let _ = s.recv_by(&sub, w.clock().now() + Duration::from_millis(5));
    }
    let _ = s.disposition(sig);
    let _ = s.ignore(Signal::URG);
    let _ = s.kill(os.getpid(), null);
    let _ = s.killpg(os.getpgrp(), null);
    let _ = s.tgkill(os.gettid(), null);
    let _ = s.pthread_sigmask(MaskHow::Block, SignalSet::EMPTY);
    if let Ok(me) = os.pidfd_open(os.getpid()) {
        let _ = s.pidfd_send_signal(&me, null);
    }
    // SAFETY: the default runs no handler.
    let _ = unsafe { s.sigaction(Signal::WINCH, SigAction::new(SigHandler::Default)) };
    let stack: &'static mut [u8] = Box::leak(vec![0u8; 256 * 1024].into_boxed_slice());
    // SAFETY: the stack is leaked, so live for the process, and used for nothing else.
    let _ = unsafe { s.sigaltstack(Some(AltStack::new(stack))) };
}
