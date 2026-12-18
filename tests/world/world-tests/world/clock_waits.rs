//! Every wait with a deadline answers "nothing yet" only once the world's own clock has passed
//! the deadline, on a clock that does not move with real time: a clock nothing moves holds the
//! wait, and a clock a pump moves slower than real time ends it at its own pace.
//!
//! Doors: the `_by` calls of `Os`, `Net`, `Processes`, `Signals` and `Threads` on
//! `parts! { clock: ManualClock }`, and the conformance cases that wait.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use worldports::{
    Clock, Command, Event, EventfdFlags, Interest, Net, Os, PollEntry, Processes, Signal, Signals, Threads, Timestamp, Token, World,
    conformance::{self, ListedCase, Served},
};
use worldports_host::{Host, ManualClock, Parts, parts};

use crate::{alone, conformance::RealFork, os_ring::small};

/// A date for the clocks here.
const START: &str = "2026-12-17T14:30:00Z";

/// A thread that moves a manual clock while it lives: every 200 µs, by the real time since its
/// last move times `rate`.
pub(crate) struct Pump {
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Pump {
    /// Starts moving `clock` at `rate` simulated seconds a real second.
    pub(crate) fn start(clock: &ManualClock, rate: f64) -> Self {
        let (clock, stop) = (clock.clone(), Arc::new(AtomicBool::new(false)));
        let stopped = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            let mut last = Instant::now();
            while !stopped.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_micros(200));
                let now = Instant::now();
                clock.advance((now - last).mul_f64(rate));
                last = now;
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().expect("the pump ends");
        }
    }
}

/// A world on a manual clock nothing moves.
fn still() -> Parts<ManualClock> {
    parts! { clock: ManualClock::at(START) }
}

/// Runs `wait` with a deadline 10 ms ahead on a clock nothing moves: it is still waiting after
/// 80 ms of real time, and answers "nothing yet" (`true` from `wait`) once the clock is moved
/// past the deadline.
#[track_caller]
fn held_until_the_clock_passes(call: &str, wait: impl FnOnce(&Parts<ManualClock>, Timestamp) -> bool + Send) {
    let w = still();
    let deadline = w.clock().now() + Duration::from_millis(10);
    let (answered, answer) = mpsc::channel();
    thread::scope(|scope| {
        let world = &w;
        scope.spawn(move || {
            let _ = answered.send(wait(world, deadline));
        });
        let early = answer.recv_timeout(Duration::from_millis(80));
        assert!(early.is_err(), "`{call}` answered before the world's clock reached its deadline");
        w.clock().advance(Duration::from_millis(20));
        let nothing_yet = answer
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("`{call}` did not answer once its deadline had passed"));
        assert!(nothing_yet, "`{call}` answered something with nothing to answer");
    });
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_system_calls_wait_for_the_worlds_clock() {
    let word = AtomicU32::new(7);
    held_until_the_clock_passes("os.futex_wait_by", |w, by| w.os().futex_wait_by(&word, 7, by).is_none());

    held_until_the_clock_passes("os.poll_by", |w, by| {
        let fd = w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd");
        let mut entries = [PollEntry::new(&fd, Interest::READABLE)];
        w.os().poll_by(&mut entries, by).expect("poll_by").is_none()
    });

    held_until_the_clock_passes("os.eventfd_read_by", |w, by| {
        let fd = w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd");
        w.os().eventfd_read_by(&fd, by).expect("eventfd_read_by").is_none()
    });

    held_until_the_clock_passes("os.poller_wait_by", |w, by| {
        let os = w.os();
        let (poller, fd) = (os.poller_create().expect("poller_create"), os.eventfd(0, EventfdFlags::empty()).expect("eventfd"));
        os.poller_add(&poller, &fd, Interest::READABLE, Token(1)).expect("poller_add");
        let mut events = [Event::default(); 4];
        os.poller_wait_by(&poller, &mut events, by).expect("poller_wait_by").is_none()
    });

    held_until_the_clock_passes("os.ring_enter_by", |w, by| {
        let mut ring = w.os().ring_setup(small()).expect("ring_setup");
        w.os().ring_enter_by(&mut ring, 1, by).expect("ring_enter_by").is_none()
    });
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_network_waits_for_the_worlds_clock() {
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    held_until_the_clock_passes("net.recv_from_by", |w, by| {
        let socket = w.net().udp_bind(loopback, &[]).expect("udp_bind");
        w.net().recv_from_by(&socket, &mut [0; 16], by).expect("recv_from_by").is_none()
    });
    held_until_the_clock_passes("net.poll_by", |w, by| {
        let socket = w.net().udp_bind(loopback, &[]).expect("udp_bind");
        w.net().poll_by(&socket, Interest::READABLE, by).expect("poll_by").is_none()
    });
    held_until_the_clock_passes("net.tcp_accept_by", |w, by| {
        let listener = w.net().tcp_listen(loopback, 4, &[]).expect("tcp_listen");
        w.net().tcp_accept_by(&listener, by).expect("tcp_accept_by").is_none()
    });
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_processes_and_threads_wait_for_the_worlds_clock() {
    let mut cat = Command::new("cat");
    cat.stdin = worldports::Stdio::Pipe;
    cat.stdout = worldports::Stdio::Pipe;
    held_until_the_clock_passes("processes.wait_by", |w, by| {
        // `cat` ends when its input does, as the pipes drop after the wait.
        let (child, pipes) = w.processes().spawn(&cat, &[]).expect("spawn");
        let nothing_yet = w.processes().wait_by(&child, by).expect("wait_by").is_none();
        drop(pipes);
        w.clock().advance(Duration::from_secs(1));
        nothing_yet && w.processes().wait_by(&child, w.clock().now() + Duration::from_secs(3600)).expect("wait_by").is_some()
    });
    held_until_the_clock_passes("processes.read_by", |w, by| {
        let (_child, pipes) = w.processes().spawn(&cat, &[]).expect("spawn");
        let out = pipes.stdout.as_ref().expect("stdout");
        w.processes().read_by(out, &mut [0; 16], by).expect("read_by").is_none()
    });
    held_until_the_clock_passes("threads.park_by", |w, by| w.threads().park_by(by).is_none());
    held_until_the_clock_passes("threads.join_by", |w, by| {
        let (release, held) = mpsc::channel::<()>();
        let mut handle = w.threads().spawn("held", move || held.recv().is_err()).expect("spawn");
        let nothing_yet = w.threads().join_by(&mut handle, by).expect("join_by").is_none();
        drop(release);
        w.clock().advance(Duration::from_secs(1));
        nothing_yet && w.threads().join_by(&mut handle, w.clock().now() + Duration::from_secs(3600)).expect("join_by").is_some()
    });
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_subscription_waits_for_the_worlds_clock() {
    if !alone() {
        return;
    }
    held_until_the_clock_passes("signals.recv_by", |w, by| {
        let subscription = w.signals().subscribe(Signal::USR1).expect("subscribe");
        w.signals().recv_by(&subscription, by).expect("recv_by").is_none()
    });
}

/// A wait ends early for what it waits for, whatever the clock does.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_wait_on_a_clock_nothing_moves_still_ends_when_its_event_comes() {
    let w = still();
    let far = w.clock().now() + Duration::from_secs(3600);
    let fd = w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd");
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(20));
            w.os().eventfd_write(&fd, 3).expect("eventfd_write");
        });
        assert_eq!(w.os().eventfd_read_by(&fd, far).expect("eventfd_read_by").map(std::num::NonZero::get), Some(3));
    });
}

/// The conformance cases that wait on the clock pass on a manual clock that a pump moves at
/// half the pace of real time, where a wait timed on real time would answer at half its
/// deadline; among them the nine timing cases.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_cases_that_wait_pass_on_a_pumped_manual_clock() {
    if !alone() {
        return;
    }
    let clock = ManualClock::at(START);
    let w = parts! { clock: clock.clone() };
    let _pump = Pump::start(&clock, 0.5);
    let waiting: Vec<_> = conformance::cases().chain(conformance::fork_cases()).filter(ListedCase::waits).collect();
    let timing = [
        "sleep_by_deadline",
        "futex_deadline",
        "spin_deadline",
        "threads_barrier",
        "threads_condvar_retake_deadline",
        "threads_join_deadline",
        "threads_join_tls_destructor",
        "threads_lock_deadline",
        "threads_park_deadline",
    ];
    assert!(
        timing.iter().all(|name| waiting.iter().any(|case| case.name() == *name)),
        "the timing cases are among the cases that wait"
    );
    let served = Served {
        own_process: true,
        forker: Some(&RealFork),
        ..Served::everything()
    };
    for case in &waiting {
        let outcome = served.outcome(&w, case);
        assert!(matches!(outcome, conformance::Outcome::Passed), "{}: {outcome}", case.name());
    }
}

/// The whole list passes on a pumped manual clock at the pace of real time.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_whole_list_passes_on_a_manual_clock_pumped_at_real_pace() {
    if !alone() {
        return;
    }
    let clock = ManualClock::at(START);
    let w = parts! { clock: clock.clone() };
    let _pump = Pump::start(&clock, 1.0);
    let served = Served {
        own_process: true,
        forker: Some(&RealFork),
        ..Served::everything()
    };
    let report = served.check(&w);
    assert!(report.is_clean(), "{report}");
    // Only the two cases that take a probe, which this test gives none of, are not run.
    let probing: Vec<_> = conformance::probe_cases::<Host>().chain(conformance::link_cases::<Host>()).map(|case| case.name()).collect();
    assert_eq!(report.not_run().collect::<Vec<_>>(), probing, "{report}");
}
