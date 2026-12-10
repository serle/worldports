//! Conformance of the readiness driver: a poller over an eventfd, its modifiers, its waits, a
//! poller in a poller, and a forked child's refusal.

use std::{io, sync::OnceLock, thread, time::Duration};

use worldports::{Event, EventfdFlags, Forked, Interest, PollEntry, Readiness, Shutdown, Token, World, prelude::*};
use worldports_host::{Host, LibcPoller, parts};

use crate::{alike, kernel::counted, net::soon, net_messages::in_a_child};

/// The ready events as the cases compare them: each token and readiness.
fn shown(answer: io::Result<Option<&[Event]>>) -> String {
    match answer {
        Ok(None) => "none".to_owned(),
        Ok(Some(events)) => events.iter().map(|e| format!("{}:{:?}", e.token().0, e.readiness())).collect::<Vec<_>>().join(" "),
        Err(e) => format!("{:?}", e.kind()),
    }
}

/// A poller's life over an eventfd: level, edge and one-shot, modified, deleted, nested, and a
/// look with no room.
pub(crate) fn poller<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let mut events = [Event::EMPTY; 8];
    let p = os.poller_create().expect("poller_create");
    let fd = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let mut out = Vec::new();
    os.poller_add(&p, &fd, Interest::READABLE, Token(7)).expect("poller_add");
    out.push(format!("nothing {}", shown(os.poller_wait(&p, &mut events))));
    os.eventfd_write(&fd, 1).expect("eventfd_write");
    out.push(format!("level {}", shown(os.poller_wait(&p, &mut events))));
    out.push(format!("level again {}", shown(os.poller_wait(&p, &mut events))));
    out.push(format!("added twice {:?}", os.poller_add(&p, &fd, Interest::READABLE, Token(7)).map_err(|e| e.raw_os_error())));
    os.poller_modify(&p, &fd, Interest::READABLE | Interest::EDGE, Token(8)).expect("poller_modify");
    out.push(format!("edge {}", shown(os.poller_wait(&p, &mut events))));
    out.push(format!("edge again {}", shown(os.poller_wait(&p, &mut events))));
    os.poller_modify(&p, &fd, Interest::WRITABLE | Interest::ONESHOT, Token(9)).expect("poller_modify");
    out.push(format!("oneshot {}", shown(os.poller_wait(&p, &mut events))));
    out.push(format!("oneshot again {}", shown(os.poller_wait(&p, &mut events))));
    let outer = os.poller_create().expect("poller_create");
    os.poller_add(&outer, &p, Interest::READABLE, Token(1)).expect("a poller in a poller");
    os.poller_modify(&p, &fd, Interest::READABLE, Token(7)).expect("poller_modify");
    out.push(format!("nested {}", shown(os.poller_wait(&outer, &mut events))));
    out.push(format!("no room {}", shown(os.poller_wait(&p, &mut []))));
    os.poller_delete(&p, &fd).expect("poller_delete");
    out.push(format!("deleted {}", shown(os.poller_wait_by(&p, &mut events, w.clock().now()))));
    out.push(format!("deleted twice {:?}", os.poller_delete(&p, &fd).map_err(|e| e.raw_os_error())));
    out
}

/// Doors: `os.poller_create`, `os.poller_add`, `os.poller_modify`, `os.poller_delete`,
/// `os.poller_wait`, `os.poller_wait_by`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn pollers_answer_alike() {
    let host = poller(&Host);
    assert_eq!(
        host,
        [
            "nothing none",
            "level 7:Readiness(READABLE)",
            "level again 7:Readiness(READABLE)",
            "added twice Err(Some(17))",
            "edge 8:Readiness(READABLE)",
            "edge again none",
            "oneshot 9:Readiness(WRITABLE)",
            "oneshot again none",
            "nested 1:Readiness(READABLE)",
            "no room InvalidInput",
            "deleted none",
            "deleted twice Err(Some(2))",
        ]
    );
    alike(&host, &poller(&parts! {}));
    alike(&host, &poller(&counted()));
}

/// A wait by a deadline answers the event a thread makes ready during it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_wait_by_a_deadline_sees_what_becomes_ready() {
    let os = Host.os();
    let p = os.poller_create().expect("poller_create");
    let fd = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    os.poller_add(&p, &fd, Interest::READABLE, Token(3)).expect("poller_add");
    let mut events = [Event::EMPTY; 4];
    thread::scope(|s| {
        s.spawn(|| {
            thread::sleep(Duration::from_millis(20));
            Host.os().eventfd_write(&fd, 1).expect("eventfd_write");
        });
        let ready = os.poller_wait_by(&p, &mut events, soon(&Host)).expect("poller_wait_by").expect("ready before the deadline");
        assert_eq!(ready, [Event::new(Token(3), Readiness::READABLE)]);
    });
}

/// In a forked child a poller its parent made answers `Forked`.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_poller_in_a_forked_child_answers_forked() {
    if !crate::alone() {
        return;
    }
    static POLLER: OnceLock<LibcPoller> = OnceLock::new();
    POLLER.get_or_init(|| Host.os().poller_create().expect("poller_create"));
    assert!(in_a_child(|| {
        let p = POLLER.get().expect("made in the parent");
        let forked = |e: io::Error| e.get_ref().is_some_and(|e| e.is::<Forked>());
        let Ok(fd) = Host.os().eventfd(0, EventfdFlags::empty()) else { return false };
        let added = Host.os().poller_add(p, &fd, Interest::READABLE, Token(2)).is_err_and(forked);
        added && Host.os().poller_wait(p, &mut [Event::EMPTY; 1]).is_err_and(forked)
    }));
    let p = POLLER.get().expect("made");
    assert_eq!(Host.os().poller_wait(p, &mut [Event::EMPTY; 1]).map(|e| e.map(<[Event]>::len)).ok(), Some(None));
}

/// A write interest on a full socket whose peer has half-closed is not woken, by a poller or by
/// `poll`: the closed read side is asked only beside a read.
fn write_only_after_half_close<W: World>(w: &W) -> Vec<String> {
    let (net, os) = (w.net(), w.os());
    let (a, b) = net.unix_stream_pair().expect("unix_stream_pair");
    let chunk = [0u8; 64 * 1024];
    while net.send(&a, &chunk).expect("send").is_some() {}
    net.shutdown(&b, Shutdown::Write).expect("shutdown");
    let p = os.poller_create().expect("poller_create");
    os.poller_add(&p, &a, Interest::WRITABLE, Token(1)).expect("poller_add");
    let mut events = [Event::EMPTY; 4];
    let mut wakes = 0;
    let until = w.clock().now() + Duration::from_millis(20);
    while wakes < 1000 && os.poller_wait_by(&p, &mut events, until).expect("poller_wait_by").is_some() {
        wakes += 1;
    }
    let mut entries = [PollEntry::new(&a, Interest::WRITABLE)];
    let polled = os.poll_by(&mut entries, w.clock().now() + Duration::from_millis(20)).expect("poll_by");
    vec![format!("poller wakes {wakes}"), format!("poll {polled:?}")]
}

#[test]
#[cfg_attr(miri, ignore = "sockets")]
fn a_write_interest_is_not_woken_by_a_half_closed_peer() {
    let host = write_only_after_half_close(&Host);
    alike(&host, &write_only_after_half_close(&parts! {}));
    assert_eq!(host, ["poller wakes 0", "poll None"]);
}
