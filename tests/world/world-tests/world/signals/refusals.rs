//! Refusals that change nothing: a subscribe the table has no slot for leaves the signal's
//! action as it was, and the numbers the C library keeps are never sent.

use std::thread;

use worldports::{Command, Disposition, Processes, Signal, Signals, World, prelude::*};
use worldports_host::Host;

use crate::{alone, net::soon};

/// A subscribe refused for a full table leaves the signal's action as it found it.
#[test]
#[cfg_attr(miri, ignore = "real signals")]
fn a_refused_subscribe_leaves_the_disposition() {
    if !alone() {
        return;
    }
    let s = Host.signals();
    let (fill, other) = (Signal::from_raw(59), Signal::from_raw(60));
    let mut held = Vec::new();
    while let Ok(sub) = s.subscribe(fill) {
        held.push(sub);
    }
    assert!(!held.is_empty(), "a slot");
    assert_eq!(s.disposition(other).expect("disposition"), Disposition::Default);
    let refused = s.subscribe(other).map(drop).expect_err("a full table");
    assert_eq!(refused.kind(), std::io::ErrorKind::QuotaExceeded);
    assert_eq!(s.disposition(other).expect("disposition"), Disposition::Default, "a refused subscribe installed the world's handler");
    drop(held);
    // With a slot free again, the same subscribe installs the handler.
    let sub = s.subscribe(other).expect("subscribe");
    assert_eq!(s.disposition(other).expect("disposition"), Disposition::Subscribed);
    drop(sub);
}

/// 32 and 33, the C library's thread cancel and set-id signals, are refused by every send and
/// every action, so no world call cancels a thread, ends the process or takes them over.
#[test]
#[cfg_attr(miri, ignore = "real signals")]
fn the_c_librarys_signals_are_never_sent() {
    let t = thread::spawn(|| {
        let s = Host.signals();
        let os = Host.os();
        let me = os.getpid();
        let answers: Vec<_> = [32, 33]
            .into_iter()
            .flat_map(|n| {
                let sig = Signal::from_raw(n);
                [
                    s.raise(sig).map_err(|e| e.kind()),
                    s.tgkill(os.gettid(), sig).map_err(|e| e.kind()),
                    s.kill(me, sig).map_err(|e| e.kind()),
                    s.killpg(os.getpgrp(), sig).map_err(|e| e.kind()),
                ]
            })
            .collect();
        answers
    });
    let mut answers = t.join().expect("the thread runs on");
    let s = Host.signals();
    answers.extend([32, 33].map(|n| s.disposition(Signal::from_raw(n)).map(drop).map_err(|e| e.kind())));
    answers.extend([32, 33].map(|n| s.ignore(Signal::from_raw(n)).map_err(|e| e.kind())));
    let p = Host.processes();
    let sleep = Command {
        args: vec!["30".into()],
        ..Command::new("sleep")
    };
    let (child, _) = p.spawn(&sleep, &[]).expect("spawn");
    answers.extend([32, 33].map(|n| s.pidfd_send_signal(&child, Signal::from_raw(n)).map_err(|e| e.kind())));
    s.pidfd_send_signal(&child, Signal::KILL).expect("kill");
    p.wait_by(&child, soon(&Host)).expect("wait_by");
    assert!(answers.iter().all(|a| *a == Err(std::io::ErrorKind::InvalidInput)), "{answers:?}");
}
