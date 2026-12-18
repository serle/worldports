//! The completion ring's cases: a refused push hands its operation back, the bounded wait, a
//! receive pool that runs dry, a registered socket whose number is reused, an index emptied under
//! a pushed receive, a cancel, a completion's claims taken once, another ring's claims, and a ring
//! in a forked child.

use core::{mem, time::Duration};
use std::{format, io, string::String, vec::Vec};

use super::{
    Breach, Forker,
    case::{Case, SOON, is_forked},
    child::in_child,
    net::{ip_of, loopback},
};
use crate::{AsDescriptor, Clock, Completion, FixedFile, HandBackError, MemfdFlags, Net, Os, RingConfig, RingIssuer, RingOf, RingOp, Token, World};

/// A ring small enough that cases running at once stay inside the locked-memory limit.
pub(super) fn small() -> RingConfig {
    RingConfig {
        entries: 8,
        recv_slots: 2,
        send_slots: 3,
        slot_len: 4096,
        files: 4,
        big_entries: false,
        buffers: 0,
        drop_within: Duration::from_secs(1),
        sq_poll: None,
    }
}

/// One completion as a case reads it.
#[derive(Debug)]
pub(super) struct Done {
    pub(super) token: u64,
    pub(super) result: Result<usize, Option<i32>>,
    bytes: Vec<u8>,
    more: bool,
    no_buffers: bool,
}

/// Waits for `want` completions until the deadline [`SOON`] ahead, and reads every one posted.
pub(super) fn reaped<W: World, I: RingIssuer>(w: &W, case: &Case<W::Clock>, ring: &mut RingOf<W, I>, want: u32) -> Result<Vec<Done>, Breach> {
    let os = w.os();
    case.setup("os.ring_enter_by", os.ring_enter_by(ring, want, case.after(SOON)))?;
    let mut out = Vec::new();
    while let Some(c) = case.setup("os.ring_next", os.ring_next(ring))? {
        out.push(Done {
            token: c.token().0,
            result: c.result().map_err(|e| e.raw_os_error()),
            bytes: c.bytes().to_vec(),
            more: c.more(),
            no_buffers: c.no_buffers(),
        });
    }
    Ok(out)
}

/// Registers `fd` on `ring`, runs `body` with its fixed file, and unregisters it whatever `body`
/// answered, so a breach never drops a claim.
/// Returns why a world refused to take a claim back. The claim is forgotten, not dropped: the
/// case is about to report the refusal and has no ring left to give the claim to, and a claim
/// that is dropped panics in a debug build before the breach is answered.
pub(super) fn refusal<T>(refused: HandBackError<T>) -> io::Error {
    mem::forget(refused.value);
    refused.error
}

fn with_file<W: World>(
    w: &W,
    case: &Case<W::Clock>,
    ring: &mut RingOf<W>,
    fd: &(impl AsDescriptor<W::Os> + ?Sized),
    body: impl FnOnce(&mut RingOf<W>, &FixedFile) -> Result<(), Breach>,
) -> Result<(), Breach> {
    let os = w.os();
    let file = case.setup("os.ring_register", os.ring_register(ring, fd))?;
    let answer = body(ring, &file);
    let unregistered = case.setup("os.ring_unregister", os.ring_unregister(ring, file).map_err(refusal));
    answer.and(unregistered)
}

/// Checks a push refused for a full submission queue: the operation comes back whole.
///
/// The push answers `ResourceBusy` with the operation in `value`; after `ring_submit` the same
/// operation is accepted; `ring_push_or_submit` accepts one without the program's submit.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn push_hands_back<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("push_hands_back", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let mut pushed = 0u64;
    let refused = loop {
        match os.ring_push(&mut ring, RingOp::nop(Token(pushed))) {
            Ok(()) if pushed < 64 => pushed += 1,
            Ok(()) => return Err(case.breach("os.ring_push", "accepted 64 operations into a queue of 8 with no submit")),
            Err(e) => break e,
        }
    };
    let (kind, token) = (refused.error.kind(), refused.value.token());
    if kind == io::ErrorKind::Unsupported {
        return Err(case.unserved("os.ring_push"));
    }
    case.ensure(kind == io::ErrorKind::ResourceBusy && token == Token(pushed), "os.ring_push", || {
        format!("refused a push to a full queue with {kind:?} and handed back {token:?}, not `ResourceBusy` and {:?}", Token(pushed))
    })?;
    case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
    let again = case.served_kind("os.ring_push", os.ring_push(&mut ring, refused.value).map_err(|e| e.error.kind()))?;
    case.ensure(again.is_ok(), "os.ring_push", || format!("answered {again:?} for the handed-back operation after a submit"))?;
    let mut seen = 0;
    let end = case.after(SOON);
    while seen < pushed + 1 && w.clock().now() < end {
        seen += u64::try_from(reaped(w, &case, &mut ring, 1)?.len()).unwrap_or(0);
    }
    case.ensure(seen == pushed + 1, "os.ring_next", || format!("completed {seen} of {} operations pushed", pushed + 1))?;
    let mut fresh = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let full = loop {
        match os.ring_push(&mut fresh, RingOp::nop(Token(0))) {
            Ok(()) => {}
            Err(e) => break e.value,
        }
    };
    let forced = case.served_kind("os.ring_push_or_submit", os.ring_push_or_submit(&mut fresh, full).map_err(|e| e.error.kind()))?;
    case.ensure(forced.is_ok(), "os.ring_push_or_submit", || format!("answered {forced:?} on a full queue, where it submits and pushes"))
}

/// Checks the ring's wait: with nothing to complete, `ring_enter_by` answers `Ok(None)` at its
/// deadline, and `ring_submit` answers at once.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_enter_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_enter_deadline", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    case.nothing_by("os.ring_enter_by", |by| os.ring_enter_by(&mut ring, 1, by))?;
    let submitted = case.served("os.ring_submit", case.at_once("os.ring_submit", || os.ring_submit(&mut ring))?)?;
    case.ensure(matches!(submitted, Ok(0)), "os.ring_submit", || format!("answered {submitted:?} with nothing pushed"))?;
    case.nothing_yet("os.ring_next", || os.ring_next(&mut ring).map(|c| c.map(|c| c.token())))
}

/// Checks a receive pool that runs dry: a burst larger than the pool ends the multishot receive
/// with `no_buffers()` and `ENOBUFS`, and a re-arm after the slots return receives the rest.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_no_buffers<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os, net) = (Case::new("ring_no_buffers", w.clock()), w.os(), w.net());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let rx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let tx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let to = ip_of(net, &case, &rx)?;
    let file = case.setup("os.ring_register", os.ring_register(&mut ring, &rx))?;
    let answer = (|| -> Result<(), Breach> {
        let group = case.setup("os.ring_recv_group", os.ring_recv_group(&ring))?;
        for n in 0..4u8 {
            case.setup("net.send_to", net.send_to(&tx, &[b'0' + n], to))?;
        }
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::recv_multishot(&file, group, Token(1))).map_err(|e| e.error))?;
        let mut got = Vec::new();
        let mut ended = None;
        let end = case.after(SOON);
        while ended.is_none() && w.clock().now() < end {
            for d in reaped(w, &case, &mut ring, 1)? {
                if d.result.is_ok() && !d.bytes.is_empty() {
                    got.extend_from_slice(&d.bytes);
                }
                if !d.more {
                    ended = Some(d);
                }
            }
        }
        let Some(last) = ended else {
            return Err(case.breach("os.ring_next", "the multishot receive never ended with its pool of 2 short of a burst of 4"));
        };
        case.ensure(last.no_buffers && last.result == Err(Some(105)), "os.ring_next", || {
            format!("ended the receive with {last:?}, not `no_buffers()` and `ENOBUFS`")
        })?;
        case.ensure(got.len() == 2, "os.ring_next", || format!("received {got:?} into a pool of 2"))?;
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::recv_multishot(&file, group, Token(2))).map_err(|e| e.error))?;
        let end = case.after(SOON);
        while got.len() < 4 && w.clock().now() < end {
            for d in reaped(w, &case, &mut ring, 1)? {
                if d.result.is_ok() {
                    got.extend_from_slice(&d.bytes);
                }
            }
        }
        got.sort_unstable();
        case.ensure(got == b"0123", "os.ring_next", || {
            format!("received {:?} after the re-arm, not the four datagrams", String::from_utf8_lossy(&got))
        })?;
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::cancel(Token(2), Token(3))).map_err(|e| e.error))?;
        reaped(w, &case, &mut ring, 1)?;
        Ok(())
    })();
    let unregistered = case.setup("os.ring_unregister", os.ring_unregister(&mut ring, file).map_err(refusal));
    answer.and(unregistered)
}

/// Checks that a receive acts on the socket registered, not on a descriptor number.
///
/// The receive is pushed, the socket's own descriptor closed and its number likely reused by
/// another socket before the submit: it receives the registered socket's datagram, never the
/// other's.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_registered_descriptor<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os, net) = (Case::new("ring_registered_descriptor", w.clock()), w.os(), w.net());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let rx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let to = ip_of(net, &case, &rx)?;
    let file = case.setup("os.ring_register", os.ring_register(&mut ring, &rx))?;
    let answer = (|| -> Result<(), Breach> {
        let group = case.setup("os.ring_recv_group", os.ring_recv_group(&ring))?;
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::recv(&file, group, Token(1))).map_err(|e| e.error))?;
        drop(rx);
        let other = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
        let other_at = ip_of(net, &case, &other)?;
        let tx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
        case.setup("net.send_to", net.send_to(&tx, b"other", other_at))?;
        case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        case.setup("net.send_to", net.send_to(&tx, b"registered", to))?;
        let done = reaped(w, &case, &mut ring, 1)?;
        let got: Vec<_> = done.iter().filter(|d| d.token == 1).map(|d| d.bytes.clone()).collect();
        case.ensure(got == [b"registered".to_vec()], "os.ring_push", || {
            format!("the receive answered {done:?}, not the registered socket's datagram")
        })?;
        Ok(())
    })();
    let unregistered = case.setup("os.ring_unregister", os.ring_unregister(&mut ring, file).map_err(refusal));
    answer.and(unregistered)
}

/// Checks that an entry unregistered under a pushed receive is not reused while it runs.
///
/// Another socket is registered after the unregister: the receive acts on the socket it was
/// pushed for, or is cancelled, never receiving the other's datagram; the entry stays closing
/// until the receive completes, and then empties.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_index_reuse<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os, net) = (Case::new("ring_index_reuse", w.clock()), w.os(), w.net());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(RingConfig { files: 2, ..small() }))?;
    let (a, b) = (case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?, case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?);
    let (a_at, b_at) = (ip_of(net, &case, &a)?, ip_of(net, &case, &b)?);
    let tx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let first = case.setup("os.ring_register", os.ring_register(&mut ring, &a))?;
    let group = case.setup("os.ring_recv_group", os.ring_recv_group(&ring))?;
    let pushed = os.ring_push(&mut ring, RingOp::recv(&first, group, Token(1))).map_err(|e| e.error);
    case.setup("os.ring_unregister", os.ring_unregister(&mut ring, first).map_err(refusal))?;
    case.setup("os.ring_push", pushed)?;
    let closing = case.setup("os.ring_stats", os.ring_stats(&ring))?.closing;
    case.ensure(closing == 1, "os.ring_unregister", || format!("left {closing} entries closing under a pushed receive, not 1"))?;
    with_file(w, &case, &mut ring, &b, |ring, _second| {
        case.setup("net.send_to", net.send_to(&tx, b"other", b_at))?;
        case.setup("os.ring_submit", os.ring_submit(ring))?;
        case.setup("net.send_to", net.send_to(&tx, b"pushed for", a_at))?;
        let done = reaped(w, &case, ring, 1)?;
        let own = done
            .iter()
            .filter(|d| d.token == 1)
            .all(|d| d.bytes == b"pushed for" || (d.bytes.is_empty() && d.result == Err(Some(125))));
        let any = done.iter().any(|d| d.token == 1);
        case.ensure(any && own, "os.ring_push", || {
            format!("the receive answered {done:?}, not the datagram of the socket it was pushed for, nor `ECANCELED`")
        })?;
        let end = case.after(SOON);
        let mut closing = 1;
        while closing != 0 && w.clock().now() < end {
            let _ = os.ring_enter_by(ring, 0, case.after(Duration::from_millis(5)));
            while case.setup("os.ring_next", os.ring_next(ring))?.is_some() {}
            closing = case.setup("os.ring_stats", os.ring_stats(ring))?.closing;
        }
        case.ensure(closing == 0, "os.ring_stats", || "kept the entry closing after its receive completed".into())
    })
}

/// Checks a cancel: a receive cancelled by its token completes with `ECANCELED`, and the slot a
/// completion carries is taken once.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_cancel<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os, net) = (Case::new("ring_cancel", w.clock()), w.os(), w.net());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let rx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let file = case.setup("os.ring_register", os.ring_register(&mut ring, &rx))?;
    let answer = (|| -> Result<(), Breach> {
        let group = case.setup("os.ring_recv_group", os.ring_recv_group(&ring))?;
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::recv(&file, group, Token(1))).map_err(|e| e.error))?;
        case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::cancel(Token(1), Token(2))).map_err(|e| e.error))?;
        let done = reaped(w, &case, &mut ring, 2)?;
        let cancelled = done.iter().find(|d| d.token == 1).map(|d| d.result);
        case.ensure(cancelled == Some(Err(Some(125))), "os.ring_next", || {
            format!("completed the cancelled receive {cancelled:?}, not `ECANCELED`")
        })?;

        let tx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
        case.setup("net.send_to", net.send_to(&tx, b"SPX", ip_of(net, &case, &rx)?))?;
        case.setup("os.ring_push", os.ring_push(&mut ring, RingOp::recv(&file, group, Token(3))).map_err(|e| e.error))?;
        case.setup("os.ring_enter_by", os.ring_enter_by(&mut ring, 1, case.after(SOON)))?;
        let (first, second) = {
            let Some(mut c) = case.setup("os.ring_next", os.ring_next(&mut ring))? else {
                return Err(case.breach("os.ring_enter_by", "answered with no completion posted"));
            };
            (c.take_slot(), c.take_slot().is_none())
        };
        let Some(slot) = first else {
            return Err(case.breach("Completion::take_slot", "answered `None` for a receive's slot"));
        };
        case.ensure(second, "Completion::take_slot", || "answered the slot twice".into())?;
        case.setup("os.ring_give_back", os.ring_give_back(&mut ring, slot).map_err(refusal))?;
        Ok(())
    })();
    let unregistered = case.setup("os.ring_unregister", os.ring_unregister(&mut ring, file).map_err(refusal));
    answer.and(unregistered)
}

/// Checks that another ring's claims are refused with `InvalidInput` and handed back: a slot given
/// back, and a fixed file unregistered.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn ring_foreign_claim<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_foreign_claim", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let mut other = case.setup("os.ring_setup", os.ring_setup(small()))?;
    let slot = case.setup("os.ring_take_slot", os.ring_take_slot(&mut ring))?;
    let slot = slot.ok_or_else(|| case.breach("os.ring_take_slot", "answered `None` on a fresh ring"))?;
    let refused = os.ring_give_back(&mut other, slot).map_err(|e| (e.error.kind(), e.value));
    let slot = match refused {
        Err((io::ErrorKind::InvalidInput, slot)) => slot,
        Err((kind, slot)) => {
            mem::forget(slot);
            if kind == io::ErrorKind::Unsupported {
                return Err(case.unserved("os.ring_give_back"));
            }
            return Err(case.breach("os.ring_give_back", format!("refused another ring's slot with {kind:?}, not `InvalidInput`")));
        }
        Ok(()) => return Err(case.breach("os.ring_give_back", "took another ring's slot")),
    };
    case.setup("os.ring_give_back", os.ring_give_back(&mut ring, slot).map_err(refusal))?;
    let fd = case.setup("os.memfd_create", os.memfd_create(c"ring-foreign", MemfdFlags::CLOEXEC))?;
    let file = case.setup("os.ring_register", os.ring_register(&mut ring, &fd))?;
    let refused = os.ring_unregister(&mut other, file).map_err(|e| (e.error.kind(), e.value));
    let file = match refused {
        Err((io::ErrorKind::InvalidInput, file)) => file,
        Err((kind, file)) => {
            mem::forget(file);
            if kind == io::ErrorKind::Unsupported {
                return Err(case.unserved("os.ring_unregister"));
            }
            return Err(case.breach("os.ring_unregister", format!("refused another ring's fixed file with {kind:?}, not `InvalidInput`")));
        }
        Ok(()) => return Err(case.breach("os.ring_unregister", "unregistered another ring's fixed file")),
    };
    case.setup("os.ring_unregister", os.ring_unregister(&mut ring, file).map_err(refusal))
}

/// Checks a ring in a forked child: each call on it answers `Forked`, `ring_next` and `ring_stats`
/// included, and a new ring there works; the parent's ring still answers after.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's check fails.
pub fn ring_forked<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_forked", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(small()))?;
    in_child(case.name, forker, || {
        let taken = case.served("os.ring_take_slot", os.ring_take_slot(&mut ring))?.map(|s| s.is_some());
        case.ensure(taken.as_ref().is_err_and(is_forked), "os.ring_take_slot", || {
            format!("answered {taken:?} in a forked child, not `Forked`")
        })?;
        let stats = case.served("os.ring_stats", os.ring_stats(&ring))?.map(|s| s.in_flight);
        case.ensure(stats.as_ref().is_err_and(is_forked), "os.ring_stats", || format!("answered {stats:?} in a forked child, not `Forked`"))?;
        let next = case.served("os.ring_next", os.ring_next(&mut ring))?.map(|c| c.map(|c| c.token()));
        case.ensure(next.as_ref().is_err_and(is_forked), "os.ring_next", || format!("answered {next:?} in a forked child, not `Forked`"))?;
        let submitted = case.served("os.ring_submit", os.ring_submit(&mut ring))?;
        case.ensure(submitted.as_ref().is_err_and(is_forked), "os.ring_submit", || {
            format!("answered {submitted:?} in a forked child, not `Forked`")
        })?;
        case.setup("os.ring_setup", os.ring_setup(small())).map(drop)
    })?;
    let slot = case.setup("os.ring_take_slot", os.ring_take_slot(&mut ring))?;
    let slot = slot.ok_or_else(|| case.breach("os.ring_take_slot", "answered `None` in the parent after the fork"))?;
    case.setup("os.ring_give_back", os.ring_give_back(&mut ring, slot).map_err(refusal))
}
