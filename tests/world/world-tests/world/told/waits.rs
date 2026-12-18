//! Every wait of the system calls part on descriptors, with the poller's other calls, each made
//! once at a site.

use std::{
    num::NonZeroU32,
    sync::atomic::{AtomicU32, AtomicU64},
    time::Duration,
};

use worldports::{Event, EventfdFlags, Interest, PollEntry, Token, World, conformance::Breach, os_calls, prelude::*};

use super::{Lines, told};

/// Polls an eventfd alone and through a poller; its answer is the lines the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn waits<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let passed = w.clock().now();
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let quotes = told!(lines, w, os_calls::Eventfd, eventfd(1, EventfdFlags::empty())).expect("eventfd");
    let _ = told!(lines, w, os_calls::Poll, poll(&mut [PollEntry::new(&quotes, Interest::READABLE)]));
    let _ = told!(lines, w, os_calls::PollBy, poll_by(&mut [PollEntry::new(&quotes, Interest::READABLE)], passed));
    let _ = told!(lines, w, os_calls::EventfdRead, eventfd_read(&quotes));
    // Nothing is left to read, then there is no room to write: each call waits, looks again, and is
    // told once.
    let _ = told!(lines, w, os_calls::EventfdReadBy, eventfd_read_by(&quotes, soon(w)));
    let _ = told!(lines, w, os_calls::EventfdWrite, eventfd_write(&quotes, u64::MAX - 1));
    let _ = told!(lines, w, os_calls::EventfdWriteBy, eventfd_write_by(&quotes, 1, soon(w)));

    let p = told!(lines, w, os_calls::PollerCreate, poller_create()).expect("poller_create");
    let mut events = [Event::EMPTY; 2];
    let _ = told!(lines, w, os_calls::PollerAdd, poller_add(&p, &quotes, Interest::READABLE, Token(1)));
    let _ = told!(lines, w, os_calls::PollerModify, poller_modify(&p, &quotes, Interest::READABLE, Token(2)));
    let _ = told!(lines, w, os_calls::PollerWait, poller_wait(&p, &mut events));
    let _ = told!(lines, w, os_calls::PollerWaitBy, poller_wait_by(&p, &mut events, passed));
    let _ = told!(lines, w, os_calls::PollerDelete, poller_delete(&p, &quotes));
    Ok(lines.text())
}

/// The waits on a word, each with nothing to find, and the machine's facts; its answer is the lines
/// the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn words<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let (last, volume) = (AtomicU32::new(5912), AtomicU64::new(5912));
    let _ = told!(lines, w, os_calls::FutexWaitBy, futex_wait_by(&last, 5912, soon(w)));
    let _ = told!(lines, w, os_calls::FutexWake, futex_wake(&last, 1));
    let _ = told!(lines, w, os_calls::FutexWaitBitsetBy, futex_wait_bitset_by(&last, 5912, NonZeroU32::MIN, soon(w)));
    let _ = told!(lines, w, os_calls::FutexWakeBitset, futex_wake_bitset(&last, 1, NonZeroU32::MIN));
    let _ = told!(lines, w, os_calls::SpinWaitBy, spin_wait_by(&last, 5912, soon(w)));
    let _ = told!(lines, w, os_calls::SpinWait64By, spin_wait64_by(&volume, 5912, soon(w)));
    let _ = told!(lines, w, os_calls::SpinUntilBy, spin_until_by(&[], soon(w), || None::<()>));
    let _ = told!(lines, w, os_calls::PageSize, page_size());
    let _ = told!(lines, w, os_calls::CpuFeatures, cpu_features());
    told!(lines, w, os_calls::ReportLeak, report_leak("told probe", format_args!("a report, not a leak")));
    Ok(lines.text())
}
