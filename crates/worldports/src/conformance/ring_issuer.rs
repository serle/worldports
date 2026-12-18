//! A single-issuer ring's case: it works on the thread that made it, refuses every call from
//! another thread with [`OtherIssuer`], and works again once back on its maker.

use std::{format, io, vec::Vec};

use super::{
    Breach,
    case::{Case, SOON},
    ring::{reaped, refusal, small},
};
use crate::{Os, OtherIssuer, RingConfig, RingOp, SingleIssuer, SqPoll, Threads, Token, World};

/// A ring sent to another thread against its type, as an `unsafe impl Send` of a program's own
/// could, to see its calls refused there.
struct Sent<R>(R);

impl<R> Sent<R> {
    /// Returns the ring. A method, so that a closure calling it captures the whole wrapper.
    fn ring(&mut self) -> &mut R {
        &mut self.0
    }
}

// SAFETY: the case's one ring goes to its one other thread and comes back by the join, which the
// maker waits for, so no two threads reach it at once; and each call made off the maker's thread
// is one a world refuses before it touches the ring, the rule under test.
#[expect(unsafe_code, reason = "the rule under test is for code that gets round the type")]
unsafe impl<R> Send for Sent<R> {}

/// Whether `e` is the refusal of a call from a thread that may not enter the ring.
fn other_issuer(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied && e.get_ref().is_some_and(|inner| inner.is::<OtherIssuer>())
}

/// Checks that a single-issuer ring works on the thread that made it and on no other.
///
/// One with a submission thread is refused `InvalidInput`. A no-op pushed on the ring's maker
/// completes; on another thread, where only `unsafe` code can bring it, a push and a submit each
/// answer [`OtherIssuer`]; back on its maker a no-op completes again.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_single_issuer<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_single_issuer", w.clock()), w.os());
    let polled = RingConfig {
        sq_poll: Some(SqPoll::default()),
        ..small()
    };
    let polled = case.served("os.ring_setup_single_issuer", os.ring_setup_single_issuer(polled).map(drop))?;
    case.ensure(polled.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::InvalidInput), "os.ring_setup_single_issuer", || {
        format!("answered {polled:?} for a ring with a submission thread, not `InvalidInput`")
    })?;
    let mut ring = case.setup("os.ring_setup_single_issuer", os.ring_setup_single_issuer(small()))?;
    completes::<W>(w, &case, &mut ring, 1)?;
    let (theirs, mut sent) = (w.clone(), Sent(ring));
    let mut handle = case.setup(
        "threads.spawn",
        w.threads().spawn("case-issuer", move || {
            let os = theirs.os();
            let pushed = os.ring_push(sent.ring(), RingOp::nop(Token(2))).map_err(refusal);
            let submitted = os.ring_submit(sent.ring()).map(drop);
            ([pushed, submitted], sent)
        }),
    )?;
    let ([pushed, submitted], Sent(mut ring)) = match case.served("threads.join_by", w.threads().join_by(&mut handle, case.after(SOON)))? {
        Ok(Some(Ok(answer))) => answer,
        other => return Err(case.breach("threads.join_by", format!("answered {:?} for the other thread", other.map(|j| j.map(|r| r.is_ok()))))),
    };
    for (call, answer) in [("os.ring_push", pushed), ("os.ring_submit", submitted)] {
        let answer = case.served(call, answer)?;
        case.ensure(answer.as_ref().is_err_and(other_issuer), call, || {
            format!("answered {answer:?} on a thread other than the single-issuer ring's maker, not `OtherIssuer`")
        })?;
    }
    completes::<W>(w, &case, &mut ring, 3)
}

/// Pushes a no-op of token `token` and checks that it completes, alone and with 0.
fn completes<W: World>(w: &W, case: &Case<W::Clock>, ring: &mut <W::Os as Os>::Ring<SingleIssuer>, token: u64) -> Result<(), Breach> {
    case.setup("os.ring_push", w.os().ring_push(ring, RingOp::nop(Token(token))).map_err(refusal))?;
    let done: Vec<_> = reaped(w, case, ring, 1)?.into_iter().map(|d| (d.token, d.result)).collect();
    case.ensure(done == [(token, Ok(0))], "os.ring_next", || {
        format!("reaped {done:?} on the single-issuer ring's maker, not the no-op {token}")
    })
}
