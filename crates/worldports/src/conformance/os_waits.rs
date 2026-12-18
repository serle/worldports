//! The system calls' waits: the futex, the spins, `poll` and the poller, each "nothing yet" at
//! once and at its deadline, and what each answers when there is something.

use core::{num::NonZeroU32, time::Duration};
use std::{
    format,
    io::ErrorKind,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    vec::Vec,
};

use super::{
    Breach,
    case::{Case, SOON, nothing_by_rescued, nothing_yet_rescued},
    net::{ip_of, loopback, socket_path},
};
use crate::{AsDescriptor, Clock, Event, EventfdFlags, Fs, Interest, Net, Os, PollEntry, Readiness, StatusFlag, StatusFlags, Threads, Token, WaitEnd, Watched, World};

/// Checks `futex_wait_by`: `None` at the deadline with the word unchanged, `Changed` at once on a
/// word that differs, and `Woken` on a wake from another thread.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn futex_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("futex_deadline", w.clock()), w.os());
    let word = Arc::new(AtomicU32::new(0));
    case.nothing_by("os.futex_wait_by", |by| os.futex_wait_by(&word, 0, by))?;
    let changed = case.at_once("os.futex_wait_by", || os.futex_wait_by(&word, 1, case.after(SOON)))?;
    case.ensure(changed == Some(WaitEnd::Changed), "os.futex_wait_by", || {
        format!("answered {changed:?} on a word that differs, not `Changed`")
    })?;
    let (theirs, waiter) = (Arc::clone(&word), w.clone());
    let mut h = case.setup(
        "threads.spawn",
        w.threads().spawn("case-futex", move || waiter.os().futex_wait_by(&theirs, 0, waiter.clock().now() + SOON)),
    )?;
    let end = case.after(SOON);
    while os.futex_wake(&word, 1) == 0 && w.clock().now() < end {
        w.threads().park_by(case.after(Duration::from_millis(1)));
    }
    let joined = case.served("threads.join_by", w.threads().join_by(&mut h, case.after(SOON)))?;
    case.ensure(matches!(joined, Ok(Some(Ok(Some(WaitEnd::Woken))))), "os.futex_wait_by", || {
        format!("the woken waiter answered {joined:?}, not `Woken`")
    })
}

/// Checks the masked futex: a wake reaches a waiter only through a mask that shares its bit.
///
/// `futex_wait_bitset_by` answers `None` at the deadline and `Changed` at once as
/// `futex_wait_by` does; a waiter of one bit is woken by a wake of a mask that holds it, and
/// never by one that does not.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn futex_bitset<W: World>(w: &W) -> Result<(), Breach> {
    const WAIT: &str = "os.futex_wait_bitset_by";
    const WAKE: &str = "os.futex_wake_bitset";
    let (case, os) = (Case::new("futex_bitset", w.clock()), w.os());
    let (reader, writer, both) = (NonZeroU32::MIN, NonZeroU32::MIN.saturating_add(1), NonZeroU32::MIN.saturating_add(2));
    let word = Arc::new(AtomicU32::new(0));
    let changed = case.served(WAIT, case.at_once(WAIT, || os.futex_wait_bitset_by(&word, 1, reader, case.after(SOON)))?)?;
    case.ensure(matches!(changed, Ok(Some(WaitEnd::Changed))), WAIT, || {
        format!("answered {changed:?} on a word that differs, not `Changed`")
    })?;
    case.nothing_by(WAIT, |by| os.futex_wait_bitset_by(&word, 0, reader, by))?;
    let (theirs, waiter) = (Arc::clone(&word), w.clone());
    let mut h = case.setup(
        "threads.spawn",
        w.threads()
            .spawn("case-futex-bits", move || waiter.os().futex_wait_bitset_by(&theirs, 0, reader, waiter.clock().now() + SOON)),
    )?;
    let end = case.after(SOON);
    loop {
        let other = case.served(WAKE, os.futex_wake_bitset(&word, 1, writer))?;
        case.ensure(matches!(other, Ok(0)), WAKE, || format!("a wake of another bit answered {other:?}, where it wakes nobody"))?;
        let woken = case.served(WAKE, os.futex_wake_bitset(&word, 1, both))?;
        case.ensure(matches!(woken, Ok(0 | 1)), WAKE, || format!("a wake of one waiter answered {woken:?}"))?;
        if matches!(woken, Ok(1)) || w.clock().now() >= end {
            break;
        }
        w.threads().park_by(case.after(Duration::from_millis(1)));
    }
    let joined = case.served("threads.join_by", w.threads().join_by(&mut h, case.after(SOON)))?;
    case.ensure(matches!(joined, Ok(Some(Ok(Ok(Some(WaitEnd::Woken)))))), WAIT, || {
        format!("the waiter of one bit, woken by a mask that holds it, answered {joined:?}, not `Woken`")
    })
}

/// Checks the spins.
///
/// `spin_wait_by` and `spin_wait64_by` answer `None` at the deadline with the word unchanged and
/// the new value at once when it differs; `spin_until_by` answers `None` at the deadline while
/// `done` answers `None`, and the value of a `done` that is `Some`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn spin_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("spin_deadline", w.clock()), w.os());
    let (word, wide) = (AtomicU32::new(0), AtomicU64::new(0));
    case.nothing_by("os.spin_wait_by", |by| os.spin_wait_by(&word, 0, by))?;
    case.nothing_by("os.spin_wait64_by", |by| os.spin_wait64_by(&wide, 0, by))?;
    case.nothing_by("os.spin_until_by", |by| os.spin_until_by(&[Watched::U32(&word)], by, || None::<u32>))?;
    word.store(3, Ordering::SeqCst);
    let seen = case.at_once("os.spin_wait_by", || os.spin_wait_by(&word, 0, case.after(SOON)))?;
    case.ensure(seen == Some(3), "os.spin_wait_by", || format!("answered {seen:?} on a word that holds 3"))?;
    wide.store(1 << 40, Ordering::SeqCst);
    let seen = case.at_once("os.spin_wait64_by", || os.spin_wait64_by(&wide, 0, case.after(SOON)))?;
    case.ensure(seen == Some(1 << 40), "os.spin_wait64_by", || format!("answered {seen:?} on a word that holds 2^40"))?;
    let done = case.at_once("os.spin_until_by", || os.spin_until_by(&[Watched::U32(&word)], case.after(SOON), || Some(5)))?;
    case.ensure(done == Some(5), "os.spin_until_by", || format!("answered {done:?} for a `done` answering `Some(5)`"))
}

/// Checks `poll`'s shape: an `Interest` in, a `Readiness` out on the entry, the count of ready
/// entries answered; `EDGE` refused with `InvalidInput` by `os.poll` and `net.poll`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn poll_shape<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("poll_shape", w.clock()), w.os());
    let fd = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.setup("os.eventfd_write", os.eventfd_write(&fd, 1))?;
    let mut entries = [PollEntry::new(&fd, Interest::READABLE)];
    let ready = case.served("os.poll_by", os.poll_by(&mut entries, case.after(SOON)))?;
    case.ensure(matches!(ready, Ok(Some(n)) if n.get() == 1), "os.poll_by", || format!("answered {ready:?} for one ready entry"))?;
    let readiness = entries[0].readiness;
    case.ensure(readiness.contains(Readiness::READABLE), "os.poll_by", || {
        format!("set the entry's readiness to {readiness:?}, without `READABLE`")
    })?;
    let mut edge = [PollEntry::new(&fd, Interest::READABLE | Interest::EDGE)];
    let refused = case.served("os.poll", os.poll(&mut edge))?.map_err(|e| e.kind());
    case.ensure(matches!(refused, Err(ErrorKind::InvalidInput)), "os.poll", || {
        format!("answered {refused:?} for `EDGE`, not `InvalidInput`")
    })?;
    let (a, _b) = case.setup("net.unix_stream_pair", w.net().unix_stream_pair())?;
    let refused = case.served("net.poll", w.net().poll(&a, Interest::READABLE | Interest::EDGE))?.map_err(|e| e.kind());
    case.ensure(matches!(refused, Err(ErrorKind::InvalidInput)), "net.poll", || {
        format!("answered {refused:?} for `EDGE`, not `InvalidInput`")
    })
}

/// The tokens of a poller's answer.
fn tokens(answer: &[Event]) -> Vec<u64> {
    answer.iter().map(|e| e.token().0).collect()
}

/// Checks the poller: a level-triggered descriptor is reported again until drained, an
/// edge-triggered one once per arrival, each with its token.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn poller_level_and_edge<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("poller_level_and_edge", w.clock()), w.os());
    let p = case.setup("os.poller_create", os.poller_create())?;
    let level = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    let edge = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.setup("os.poller_add", os.poller_add(&p, &level, Interest::READABLE, Token(1)))?;
    case.setup("os.poller_add", os.poller_add(&p, &edge, Interest::READABLE | Interest::EDGE, Token(2)))?;
    let mut events = [Event::EMPTY; 4];
    case.setup("os.eventfd_write", os.eventfd_write(&level, 1))?;
    case.setup("os.eventfd_write", os.eventfd_write(&edge, 1))?;
    let first = case.served("os.poller_wait_by", os.poller_wait_by(&p, &mut events, case.after(SOON)))?.map(|e| e.map(tokens));
    case.ensure(matches!(&first, Ok(Some(t)) if t.contains(&1) && t.contains(&2)), "os.poller_wait_by", || {
        format!("answered {first:?} with both ready, not tokens 1 and 2")
    })?;
    let again = case.served("os.poller_wait", os.poller_wait(&p, &mut events))?.map(|e| e.map(tokens));
    case.ensure(matches!(&again, Ok(Some(t)) if t == &[1]), "os.poller_wait", || {
        format!("answered {again:?} with both undrained, not the level-triggered token 1 alone")
    })?;
    case.setup("os.eventfd_read", os.eventfd_read(&level))?;
    case.nothing_yet("os.poller_wait", || os.poller_wait(&p, &mut events).map(|e| e.map(tokens)))?;
    case.setup("os.eventfd_write", os.eventfd_write(&edge, 1))?;
    let arrival = case.served("os.poller_wait_by", os.poller_wait_by(&p, &mut events, case.after(SOON)))?.map(|e| e.map(tokens));
    case.ensure(matches!(&arrival, Ok(Some(t)) if t == &[2]), "os.poller_wait_by", || {
        format!("answered {arrival:?} for a second arrival, not the edge-triggered token 2")
    })
}

/// Checks the non-blocking rule of the system calls.
///
/// `poll`, `poller_wait`, an empty `eventfd_read` and an `eventfd_write` on a full count each
/// answer `Ok(None)` at once, on the world's eventfd, which stays non-blocking
/// ([`setfl_keeps_nonblocking`]).
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn os_nothing_yet_is_none<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("nothing_yet_is_none", w.clock()), w.os());
    let fd = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    let (late, theirs) = (w.clone(), case.setup("os.dup", os.dup(&fd))?);
    nothing_yet_rescued(w, &case, "os.eventfd_read", || os.eventfd_read(&fd), move || drop(late.os().eventfd_write(&theirs, 1)))?;
    let _ = os.eventfd_read(&fd);
    nothing_yet_rescued(w, &case, "os.poll", || os.poll(&mut [PollEntry::new(&fd, Interest::READABLE)]), || {})?;
    let p = case.setup("os.poller_create", os.poller_create())?;
    case.setup("os.poller_add", os.poller_add(&p, &fd, Interest::READABLE, Token(1)))?;
    let mut events = [Event::EMPTY; 2];
    case.nothing_yet("os.poller_wait", || os.poller_wait(&p, &mut events).map(|e| e.map(<[Event]>::len)))?;
    let full = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.setup("os.eventfd_write", os.eventfd_write(&full, u64::MAX - 1))?;
    let (late, theirs) = (w.clone(), case.setup("os.dup", os.dup(&full))?);
    nothing_yet_rescued(w, &case, "os.eventfd_write", || os.eventfd_write(&full, 1), move || drop(late.os().eventfd_read(&theirs)))
}

/// Checks that every `_by` form of the system calls answers "nothing yet" at its deadline.
///
/// With nothing to do, each answers no sooner than its deadline on the world's clock, and at
/// once for a deadline already passed: `poll_by`, `poller_wait_by` and `eventfd_read_by` on an
/// empty eventfd, `eventfd_write_by` on a full count, `futex_wait_by`, `spin_wait_by`,
/// `spin_wait64_by` and `spin_until_by`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn os_deadline_is_none<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("deadline_is_none", w.clock()), w.os());
    let fd = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.nothing_by("os.poll_by", |by| os.poll_by(&mut [PollEntry::new(&fd, Interest::READABLE)], by))?;
    case.nothing_by("os.eventfd_read_by", |by| os.eventfd_read_by(&fd, by))?;
    let p = case.setup("os.poller_create", os.poller_create())?;
    case.setup("os.poller_add", os.poller_add(&p, &fd, Interest::READABLE, Token(1)))?;
    let mut events = [Event::EMPTY; 2];
    case.nothing_by("os.poller_wait_by", |by| os.poller_wait_by(&p, &mut events, by).map(|e| e.map(<[Event]>::len)))?;
    let full = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.setup("os.eventfd_write", os.eventfd_write(&full, u64::MAX - 1))?;
    case.nothing_by("os.eventfd_write_by", |by| os.eventfd_write_by(&full, 1, by))?;
    let (word, wide) = (AtomicU32::new(0), AtomicU64::new(0));
    case.nothing_by("os.futex_wait_by", |by| os.futex_wait_by(&word, 0, by))?;
    case.nothing_by("os.spin_wait_by", |by| os.spin_wait_by(&word, 0, by))?;
    case.nothing_by("os.spin_wait64_by", |by| os.spin_wait64_by(&wide, 0, by))?;
    case.nothing_by("os.spin_until_by", |by| os.spin_until_by(&[Watched::U64(&wide)], by, || None::<u64>))
}

/// Checks that a listener and an eventfd the world made stay non-blocking, so the calls on them
/// with no per-call no-wait flag end within their bounds.
///
/// `fcntl_setfl(NonBlock, false)` answers `InvalidInput` on a TCP, a Unix stream and a Unix
/// sequenced-packet listener, an eventfd and a duplicate of it, and each still reads back
/// `NONBLOCK`. Then `tcp_accept_by`, `unix_stream_accept_by` and `unix_seqpacket_accept_by` with
/// nothing queued, and `eventfd_write_by` on a full count, each answer `Ok(None)` at the deadline
/// and at once for one already passed. A call still waiting past its bound is freed by a world
/// thread (a connect made, the count read), so the case reports it instead of hanging.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn setfl_keeps_nonblocking<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os, net) = (Case::new("setfl_keeps_nonblocking", w.clock()), w.os(), w.net());

    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 4, &[]))?;
    kept_nonblocking(w, &case, &l)?;
    let (peer, at) = (net.clone(), ip_of(net, &case, &l)?);
    let connect = move || drop(peer.tcp_connect_by(at, &[], peer.now() + SOON));
    nothing_by_rescued(w, &case, "net.tcp_accept_by", |by| net.tcp_accept_by(&l, by).map(|r| r.map(|(_, from)| from)), connect)?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 4, &[]))?;
    let (peer, theirs) = (net.clone(), path.clone());
    let connect = move || drop(peer.unix_stream_connect(&theirs, &[]));
    let accepts =
        kept_nonblocking(w, &case, &l).and_then(|()| nothing_by_rescued(w, &case, "net.unix_stream_accept_by", |by| net.unix_stream_accept_by(&l, by).map(|r| r.map(|(_, from)| from)), connect));
    let _ = w.fs().remove_file(&path);
    accepts?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_seqpacket_listen", net.unix_seqpacket_listen(&path, 4, &[]))?;
    let (peer, theirs) = (net.clone(), path.clone());
    let connect = move || drop(peer.unix_seqpacket_connect(&theirs, &[]));
    let accepts = kept_nonblocking(w, &case, &l).and_then(|()| {
        nothing_by_rescued(
            w,
            &case,
            "net.unix_seqpacket_accept_by",
            |by| net.unix_seqpacket_accept_by(&l, by).map(|r| r.map(|(_, from)| from)),
            connect,
        )
    });
    let _ = w.fs().remove_file(&path);
    accepts?;

    let full = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    kept_nonblocking(w, &case, &full)?;
    let theirs = case.setup("os.dup", os.dup(&full))?;
    kept_nonblocking(w, &case, &theirs)?;
    case.setup("os.eventfd_write", os.eventfd_write(&full, u64::MAX - 1))?;
    let late = w.clone();
    nothing_by_rescued(w, &case, "os.eventfd_write_by", |by| os.eventfd_write_by(&full, 1, by), move || drop(late.os().eventfd_read(&theirs)))
}

/// Checks that `fcntl_setfl` refuses to make `fd`, a listener or eventfd the world made,
/// blocking, and that it stays non-blocking.
fn kept_nonblocking<W: World>(w: &W, case: &Case<W::Clock>, fd: &(impl AsDescriptor<W::Os> + ?Sized)) -> Result<(), Breach> {
    let refused = case.served("os.fcntl_setfl", w.os().fcntl_setfl(fd, StatusFlag::NonBlock, false))?.map_err(|e| e.kind());
    case.ensure(matches!(refused, Err(ErrorKind::InvalidInput)), "os.fcntl_setfl", || {
        format!("answered {refused:?} turning `NonBlock` off on a listener or eventfd the world made, not `InvalidInput`")
    })?;
    let flags = case.setup("os.fcntl_getfl", w.os().fcntl_getfl(fd))?;
    case.ensure(flags.contains(StatusFlags::NONBLOCK), "os.fcntl_setfl", || format!("left {flags:?} after refusing, without `NONBLOCK`"))
}
