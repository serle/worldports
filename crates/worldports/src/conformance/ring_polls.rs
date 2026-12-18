//! The cases of a ring something polls for: the submission queue, by a kernel thread
//! (`RingConfig::sq_poll`), and the device, by a [`Polled`](crate::Polled) ring.

use core::{mem, time::Duration};
use std::{format, io, vec::Vec};

use super::{
    Breach,
    case::{Case, SOON},
    ring::{reaped, refusal, small},
};
use crate::{Clock, MemfdFlags, Os, PolledRefusal, RingConfig, RingOp, SqPoll, Token, World};

/// Checks a ring with a submission thread: pushed no-ops, more than the queue holds at once,
/// each complete once and in order, with a submit after each.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_sq_poll<W: World>(w: &W) -> Result<(), Breach> {
    /// How many no-ops: twice what [`small`]'s queue holds.
    const PUSHED: u64 = 16;
    let (case, os) = (Case::new("ring_sq_poll", w.clock()), w.os());
    let cfg = RingConfig {
        sq_poll: Some(SqPoll {
            idle: Duration::from_millis(1),
            cpu: None,
        }),
        ..small()
    };
    let mut ring = case.setup("os.ring_setup", os.ring_setup(cfg))?;
    let mut done = Vec::new();
    for token in 0..PUSHED {
        case.setup("os.ring_push_or_submit", os.ring_push_or_submit(&mut ring, RingOp::nop(Token(token))).map_err(refusal))?;
        let submitted = case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        case.ensure(submitted <= 8, "os.ring_submit", || format!("answered {submitted}, more than the queue holds"))?;
        // Half are reaped as they are pushed, and half after: the second half fills the queue.
        if token < PUSHED / 2 {
            done.extend(reaped(w, &case, &mut ring, 1)?.into_iter().map(|d| (d.token, d.result)));
        }
    }
    let left = u32::try_from(PUSHED / 2).unwrap_or(u32::MAX);
    done.extend(reaped(w, &case, &mut ring, left)?.into_iter().map(|d| (d.token, d.result)));
    let want: Vec<_> = (0..PUSHED).map(|token| (token, Ok(0))).collect();
    case.ensure(done == want, "os.ring_next", || {
        format!("reaped {done:?} on a ring with a submission thread, not each no-op once, in order")
    })
}

/// The [`PolledRefusal`] inside `answer`'s error; a breach for any other answer.
fn refused<C: Clock, T>(case: &Case<C>, call: &'static str, answer: io::Result<T>) -> Result<PolledRefusal, Breach> {
    if let Err(e) = &answer
        && let Some(why) = e.get_ref().and_then(|inner| inner.downcast_ref::<PolledRefusal>())
    {
        return Ok(*why);
    }
    let answer = case.served(call, answer)?.map(drop);
    Err(case.breach(call, format!("answered {answer:?} on a polled ring, not a `PolledRefusal`")))
}

/// Checks what a polled ring runs and what it refuses, where nothing can be polled.
///
/// A no-op completes; a memory file is refused its registration with
/// [`PolledRefusal::NoPollQueues`], and a timeout its push with [`PolledRefusal::Operation`],
/// handed back.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_polled<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_polled", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup_polled", os.ring_setup_polled(small()))?;
    case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::nop(Token(1))).map_err(refusal))?;
    let done: Vec<_> = reaped(w, &case, &mut ring, 1)?.into_iter().map(|d| (d.token, d.result)).collect();
    case.ensure(done == [(1, Ok(0))], "os.ring_next", || format!("reaped {done:?} on a polled ring, not the no-op"))?;
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-polled", MemfdFlags::CLOEXEC))?;
    // A claim answered in error is forgotten: the breach that reports it follows.
    let file = os.ring_register(&mut ring, &fd).map(mem::forget);
    let why = refused(&case, "os.ring_register", file)?;
    case.ensure(why == PolledRefusal::NoPollQueues, "os.ring_register", || format!("refused a memory file with {why:?}"))?;
    let pushed = os.ring_push(&mut ring, RingOp::timeout(case.after(SOON), Token(2)));
    let token = pushed.as_ref().err().map(|e| e.value.token());
    let why = refused(&case, "os.ring_push", pushed.map_err(refusal))?;
    case.ensure((why, token) == (PolledRefusal::Operation, Some(Token(2))), "os.ring_push", || {
        format!("refused a timeout with {why:?}, handing back {token:?}")
    })
}
