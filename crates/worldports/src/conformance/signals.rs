//! The signals' cases: a subscription woken by a delivery, "nothing yet", the poller, two
//! subscribers, no cross delivery, coalescing, refusals, a child signalled, a subscribe race, and
//! a subscription in a forked child.
//!
//! Each case subscribes to `SIGUSR1` or `SIGUSR2` and raises them in this process, so it runs in a
//! process no other test shares a disposition with.

use core::num::NonZeroU32;
use std::{ffi::OsString, format, io, io::ErrorKind, sync::Arc, vec, vec::Vec};

use super::{
    Breach, Forker,
    case::{Case, SOON, blocking, is_forked, nothing_yet_rescued},
    child::in_child,
    threads::TWO,
};
use crate::{Clock, Command, Event, ExitStatus, Interest, Os, Processes, Signal, Signals, Stdio, Threads, Token, World};

/// Receives at least one delivery on `sub` by the deadline [`SOON`] ahead.
fn received<W: World>(w: &W, case: &Case<W::Clock>, sub: &<W::Signals as Signals>::Subscription, what: &str) -> Result<(), Breach> {
    let got: io::Result<Option<NonZeroU32>> = case.served("signals.recv_by", w.signals().recv_by(sub, case.after(SOON)))?;
    case.ensure(matches!(got, Ok(Some(_))), "signals.recv_by", || format!("answered {got:?} {what}"))
}

/// Checks that a subscription to `SIGUSR1` is woken when the program signals itself, and
/// `recv_by` answers at least one.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn subscribe_and_raise<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s) = (Case::new("subscribe_and_raise", w.clock()), w.signals());
    let sub = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    case.setup("signals.raise", s.raise(Signal::USR1))?;
    received(w, &case, &sub, "after a `SIGUSR1` the program raised")
}

/// Checks a subscription with no delivery: `recv` answers `Ok(None)` at once, on a subscription
/// made blocking first, and `recv_by` answers `Ok(None)` at its deadline.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn recv_nothing_yet<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s) = (Case::new("recv_nothing_yet", w.clock()), w.signals());
    let sub = case.setup("signals.subscribe", s.subscribe(Signal::USR2))?;
    blocking(w, &case, &sub)?;
    let late = s.clone();
    nothing_yet_rescued(w, &case, "signals.recv", || s.recv(&sub), move || drop(late.raise(Signal::USR2)))?;
    let _ = s.recv(&sub);
    case.nothing_by("signals.recv_by", |by| s.recv_by(&sub, by))
}

/// Checks a subscription in a poller: a delivery wakes the poller's wait with its token, `recv`
/// answers at least one, and the next wait reports it not ready.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn signals_poller_first<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s, os) = (Case::new("signals_poller_first", w.clock()), w.signals(), w.os());
    let sub = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    let poller = case.setup("os.poller_create", os.poller_create())?;
    case.setup("os.poller_add", os.poller_add(&poller, &sub, Interest::READABLE, Token(3)))?;
    case.setup("signals.raise", s.raise(Signal::USR1))?;
    let mut events = [Event::EMPTY; 2];
    let woke = case
        .served("os.poller_wait_by", os.poller_wait_by(&poller, &mut events, case.after(SOON)))?
        .map(|e| e.map(|e| e.iter().map(|e| e.token()).collect::<Vec<_>>()));
    case.ensure(matches!(&woke, Ok(Some(t)) if t == &[Token(3)]), "os.poller_wait_by", || {
        format!("answered {woke:?} after a delivery, not the subscription's token")
    })?;
    let got = case.served("signals.recv", s.recv(&sub))?;
    case.ensure(matches!(got, Ok(Some(_))), "signals.recv", || format!("answered {got:?} after the poller reported the subscription"))?;
    case.nothing_yet("os.poller_wait", || os.poller_wait(&poller, &mut events).map(|e| e.map(<[Event]>::len)))
}

/// Checks that two subscriptions to one signal both see a delivery.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn every_subscription<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s) = (Case::new("every_subscription", w.clock()), w.signals());
    let one = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    let two = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    case.setup("signals.raise", s.raise(Signal::USR1))?;
    received(w, &case, &one, "on the first of two subscriptions")?;
    received(w, &case, &two, "on the second of two subscriptions")
}

/// Checks that a subscription to `SIGUSR2` stays unreadable when `SIGUSR1` arrives.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn no_cross_delivery<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s) = (Case::new("no_cross_delivery", w.clock()), w.signals());
    let one = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    let two = case.setup("signals.subscribe", s.subscribe(Signal::USR2))?;
    case.setup("signals.raise", s.raise(Signal::USR1))?;
    received(w, &case, &one, "after its own signal")?;
    case.nothing_yet("signals.recv", || s.recv(&two))
}

/// Checks that two deliveries coalesce: one `recv` answers at least one, and the next `Ok(None)`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn signals_coalesce<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s) = (Case::new("signals_coalesce", w.clock()), w.signals());
    let sub = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    case.setup("signals.raise", s.raise(Signal::USR1))?;
    case.setup("signals.raise", s.raise(Signal::USR1))?;
    received(w, &case, &sub, "after two deliveries")?;
    case.nothing_yet("signals.recv", || s.recv(&sub))
}

/// Checks that `KILL`, `STOP` and `SEGV` are refused with `InvalidInput`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn refused_signals<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s) = (Case::new("refused_signals", w.clock()), w.signals());
    for sig in [Signal::KILL, Signal::STOP, Signal::SEGV] {
        let answer = case.served("signals.subscribe", s.subscribe(sig))?.map(drop).map_err(|e| e.kind());
        case.ensure(answer == Err(ErrorKind::InvalidInput), "signals.subscribe", || {
            format!("answered {answer:?} for {sig:?}, not `InvalidInput`")
        })?;
    }
    Ok(())
}

/// Checks that a child signalled with `TERM` through its pidfd answers `Signalled(TERM)`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn signal_child<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("signal_child", w.clock());
    let mut cmd = Command::new("sleep");
    cmd.args = vec![OsString::from("30")];
    (cmd.stdout, cmd.stdin) = (Stdio::Null, Stdio::Null);
    let (child, _) = case.setup("processes.spawn", w.processes().spawn(&cmd, &[]))?;
    case.setup("signals.pidfd_send_signal", w.signals().pidfd_send_signal(&child, Signal::TERM))?;
    let status = case.setup("processes.wait_by", w.processes().wait_by(&child, case.after(SOON)))?;
    case.ensure(status == Some(ExitStatus::Signalled(Signal::TERM)), "signals.pidfd_send_signal", || {
        format!("the child ended {status:?}, not by `SIGTERM`")
    })
}

/// Checks two threads subscribing to one signal at once, 50 times: after each pair, one delivery
/// wakes both subscriptions.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn subscribe_race<W: World>(w: &W) -> Result<(), Breach> {
    let (case, s, t) = (Case::new("subscribe_race", w.clock()), w.signals(), w.threads());
    for _ in 0..50 {
        let barrier = Arc::new(t.barrier(TWO));
        let (theirs, b) = (w.clone(), Arc::clone(&barrier));
        let mut other = case.setup(
            "threads.spawn",
            t.spawn("case-subscribe", move || {
                theirs.threads().barrier_wait_by(&b, theirs.clock().now() + SOON);
                theirs.signals().subscribe(Signal::USR1)
            }),
        )?;
        t.barrier_wait_by(&barrier, case.after(SOON));
        let mine = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
        let theirs = match case.served("threads.join_by", t.join_by(&mut other, case.after(SOON)))? {
            Ok(Some(Ok(theirs))) => Ok(Some(Ok(case.served("signals.subscribe", theirs)?))),
            other => other,
        };
        let theirs = match theirs {
            Ok(Some(Ok(Ok(sub)))) => sub,
            other => {
                let other = other.map(|j| j.map(|r| r.map(drop)));
                return Err(case.breach("signals.subscribe", format!("the other subscriber ended {other:?}")));
            }
        };
        case.setup("signals.raise", s.raise(Signal::USR1))?;
        received(w, &case, &mine, "on one of two racing subscriptions")?;
        received(w, &case, &theirs, "on the other of two racing subscriptions")?;
    }
    Ok(())
}

/// Checks a subscription in a forked child: the inherited one answers `Forked`, a new one there
/// is woken by a signal the child raises, and that signal does not wake the parent's.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's check fails.
pub fn subscription_after_fork<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, s) = (Case::new("subscription_after_fork", w.clock()), w.signals());
    let sub = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
    in_child(case.name, forker, || {
        let inherited = case.served("signals.recv", s.recv(&sub))?;
        case.ensure(inherited.as_ref().is_err_and(is_forked), "signals.recv", || {
            format!("answered {inherited:?} in a forked child, not `Forked`")
        })?;
        let fresh = case.setup("signals.subscribe", s.subscribe(Signal::USR1))?;
        case.setup("signals.raise", s.raise(Signal::USR1))?;
        received(w, &case, &fresh, "on a subscription made in the forked child, after the child's own signal")
    })?;
    case.nothing_yet("signals.recv", || s.recv(&sub))
}
