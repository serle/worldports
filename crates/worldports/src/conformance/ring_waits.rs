//! The cases of what a reactor asks of a ring: a futex word waited for and woken through it, its
//! descriptor readable when a completion is due, and a close that never waits in the drop.

use core::sync::atomic::{AtomicU32, Ordering};
use std::{format, io, vec::Vec};

use super::{
    Breach,
    case::{Case, SOON},
    ring::{reaped, refusal, small},
};
use crate::{Clock, Event, EventfdFlags, HandBackError, Interest, Os, RingOp, Token, World};

/// Checks a futex wait and a wake pushed on a ring.
///
/// A wait whose word holds another value completes with `WouldBlock`. One whose word holds it
/// stays out until a wake of the word, which answers that it woke one; a second wake answers 0.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_futex<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_futex", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let word = AtomicU32::new(7);
    let mut run = |op, want| {
        case.setup("os.ring_push", os.ring_push(&mut ring, op).map_err(refusal))?;
        let done = reaped(w, &case, &mut ring, want)?;
        Ok::<Vec<_>, Breach>(done.into_iter().map(|d| (d.token, d.result.map_err(|e| e.map(|e| io::Error::from_raw_os_error(e).kind())))).collect())
    };
    let changed = run(RingOp::futex_wait(&word, 6, Token(1)), 1)?;
    case.ensure(changed == [(1, Err(Some(io::ErrorKind::WouldBlock)))], "os.ring_next", || {
        format!("answered {changed:?} for a futex wait whose word had changed, not `WouldBlock`")
    })?;
    let waits = run(RingOp::futex_wait(&word, 7, Token(2)), 0)?;
    case.ensure(waits.is_empty(), "os.ring_next", || format!("answered {waits:?} for a futex wait nothing woke"))?;
    word.store(8, Ordering::Release);
    let mut woken = run(RingOp::futex_wake(&word, 4, Token(3)), 2)?;
    woken.sort_unstable_by_key(|(token, _)| *token);
    case.ensure(woken == [(2, Ok(0)), (3, Ok(1))], "os.ring_next", || format!("answered {woken:?} for a wake of the word's one waiter"))?;
    let none = run(RingOp::futex_wake(&word, 4, Token(4)), 1)?;
    case.ensure(none == [(4, Ok(0))], "os.ring_next", || format!("answered {none:?} for a wake of a word nobody waits on"))
}

/// Checks that a poller reports a single-issuer ring readable when a completion is due.
///
/// The kernel runs that completion's work only once the ring is entered, and reports the ring
/// readable before: what a program that waits on many descriptors at once watches.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_readable<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_readable", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup_single_issuer", os.ring_setup_single_issuer(small()))?;
    let event = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    let poller = case.setup("os.poller_create", os.poller_create())?;
    case.setup("os.poller_add", os.poller_add(&poller, &ring, Interest::READABLE, Token(7)))?;
    let mut events = [Event::default()];
    let file = case.setup("os.ring_register", os.ring_register(&mut ring, &event))?;
    let mut body = || {
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::poll_add(&file, Interest::READABLE, Token(1))).map_err(refusal))?;
        case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        let early = case.setup("os.poller_wait", os.poller_wait(&poller, &mut events))?;
        case.ensure(early.is_none(), "os.poller_wait", || format!("answered {early:?} for a ring with nothing due"))?;
        case.setup("os.eventfd_write", os.eventfd_write(&event, 1))?;
        let by = case.after(SOON);
        // Linux arms a ring's first poll by a task work on its maker's thread, which ends a wait
        // there with `EINTR` as a signal would.
        let due = loop {
            match os.poller_wait_by(&poller, &mut events, by) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted && w.clock().now() < by => {}
                answer => break case.setup("os.poller_wait_by", answer)?.map(<[Event]>::len),
            }
        };
        case.ensure(due.is_some(), "os.poller_wait_by", || "the ring's descriptor never reported a completion due".into())?;
        let done = reaped(w, &case, &mut ring, 1)?;
        case.ensure(done.len() == 1 && done[0].token == 1, "os.ring_next", || format!("answered {done:?}, not the poll's completion"))
    };
    let answer = body();
    let unregistered = case.setup("os.ring_unregister", os.ring_unregister(&mut ring, file).map_err(refusal));
    answer.and(unregistered)
}

/// Checks a ring closed by a call.
///
/// With nothing in flight `ring_close` succeeds. With a timeout out, it closes the ring or hands
/// it back with `ResourceBusy`, its operations cancelled; `ring_close_by` closes such a ring
/// before its deadline.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_closes<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_closes", w.clock()), w.os());
    let idle = case.setup("os.ring_setup", os.ring_setup(small()))?;
    case.setup("os.ring_close", os.ring_close(idle).map_err(refusal))?;
    let waiting = || {
        let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
        let far = case.after(SOON * 60);
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::timeout(far, Token(1))).map_err(refusal))?;
        case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        Ok::<_, Breach>(ring)
    };
    if let Err(HandBackError { error, value }) = os.ring_close(waiting()?) {
        case.ensure(error.kind() == io::ErrorKind::ResourceBusy, "os.ring_close", || {
            format!("answered {error:?} with a timeout out, not `ResourceBusy`")
        })?;
        case.setup("os.ring_close_by", os.ring_close_by(value, case.after(SOON)).map_err(refusal))?;
    }
    case.setup("os.ring_close_by", os.ring_close_by(waiting()?, case.after(SOON)).map_err(refusal))
}
