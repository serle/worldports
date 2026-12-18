//! Every call of the threads part, each made once at a site.

use std::{num::NonZeroUsize, sync::mpsc, time::Duration};

use worldports::{World, conformance::Breach, prelude::*, threads_calls};

use super::{Lines, told};

/// A thread's life, and each lock and wait with something to wait for; its answer is the lines the
/// calls were made on. The thread it starts makes no call of its own, so the steps are one thread's.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn threads<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let far = w.clock().now() + Duration::from_secs(10);

    let (open, opened) = mpsc::channel::<()>();
    let mut quotes = told!(lines, w, threads_calls::Spawn, spawn("spx-quotes", move || opened.recv().is_ok())).expect("spawn");
    // The thread waits for the open, so the first two find it running, and the last waits it out.
    let _ = told!(lines, w, threads_calls::Join, join(&mut quotes));
    let _ = told!(lines, w, threads_calls::JoinBy, join_by(&mut quotes, soon(w)));
    drop(open);
    while told!(lines, w, threads_calls::JoinBy, join_by(&mut quotes, far)).expect("join_by").is_none() {}

    let me = w.threads().current();
    let _ = told!(lines, w, threads_calls::ParkBy, park_by(soon(w)));
    told!(lines, w, threads_calls::Unpark, unpark(&me));
    told!(lines, w, threads_calls::YieldNow, yield_now());

    let (book, changed) = (w.threads().mutex(5912_u64), w.threads().condvar());
    let held = told!(lines, w, threads_calls::Lock, lock(&book)).expect("free");
    // Held by this thread, so the timed lock waits out its deadline.
    let _ = told!(lines, w, threads_calls::LockBy, lock_by(&book, soon(w)));
    let _ = told!(lines, w, threads_calls::CondvarWaitBy, condvar_wait_by(&changed, held, soon(w)));
    told!(lines, w, threads_calls::CondvarNotifyOne, condvar_notify_one(&changed));
    told!(lines, w, threads_calls::CondvarNotifyAll, condvar_notify_all(&changed));
    let pair = w.threads().barrier(NonZeroUsize::new(2).expect("two"));
    let _ = told!(lines, w, threads_calls::BarrierWaitBy, barrier_wait_by(&pair, soon(w)));
    Ok(lines.text())
}
