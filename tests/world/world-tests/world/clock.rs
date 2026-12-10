//! Conformance of the clocks: reading, blocking, sleeping and starting threads.
//!
//! Doors: `clock.now`, `clock.sleep_by`, `clock.sleep_by_async`, `clock.spawn`, and the deadlines
//! `os.futex_wait` and `os.poll` read on it.

use std::{
    future::Future,
    pin::pin,
    sync::{Arc, atomic::AtomicU32},
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use outside::Bench;
use worldports::{Clock, ClockJoin, Os, PollFd, PollFlags, Spawn, Timestamp, WaitResult, WallClockId, WallTime, World};
use worldports_host::{Host, ManualClock, Parts, ProcessClock, SystemClock, parts};

use crate::on_every_world;

/// Wakes a parked thread: a minimal executor for one future.
struct Unpark(thread::Thread);
impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        thread::park();
    }
}

fn time_moves_forward_and_threads_join<W: World>(w: &W, world: &str) {
    let clock = w.clock();
    let first = clock.now();
    // On a wall clock this holds only while nobody steps the system's time between the reads.
    assert!(clock.now() >= first, "{world}: the clock does not run backwards");
    clock.sleep_by(first);
    block_on(clock.sleep_by_async(first));
    let worker = clock.clone();
    assert!(clock.spawn(move || worker.now() >= first).join(), "{world}: a clone shares the timeline");
}

#[test]
fn time_moves_forward_and_a_started_thread_joins() {
    on_every_world!(time_moves_forward_and_threads_join);
}

#[test]
fn the_system_clock_sleeps_for_real_on_any_executor() {
    let clock = SystemClock;
    let start = clock.now();
    block_on(clock.sleep_by_async(start + Duration::from_millis(20)));
    clock.sleep_by(clock.now() + Duration::from_millis(5));
    assert!(clock.now().saturating_since(start) >= Duration::from_millis(25));
}

#[test]
fn many_system_sleeps_end_in_deadline_order() {
    let clock = SystemClock;
    let start = clock.now();
    let handles: Vec<_> = (0..8u64)
        .map(|i| {
            let deadline = start + Duration::from_millis(5 * (8 - i));
            thread::spawn(move || {
                block_on(clock.sleep_by_async(deadline));
                clock.now() >= deadline
            })
        })
        .collect();
    assert!(handles.into_iter().all(|h| h.join().expect("sleeper")));
}

#[test]
fn a_task_sleeping_on_a_manual_clock_ends_when_the_test_advances() {
    let bench = Bench::new();
    let deadline = bench.clock().now() + Duration::from_secs(30);
    let program = bench.clock();
    let sleeper = thread::spawn(move || {
        block_on(program.sleep_by_async(deadline));
        program.now()
    });
    bench.clock.advance(Duration::from_secs(30));
    assert_eq!(sleeper.join().expect("sleeper"), deadline);
}

#[test]
fn a_composed_manual_clock_is_the_worlds_clock() {
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let w = parts! { clock: clock.clone() };
    clock.advance(Duration::from_secs(90));
    assert_eq!(w.clock().now(), Timestamp::ZERO + Duration::from_secs(90));
    assert_eq!(w.clock().now().to_string(), "t+90s");
}

/// Doors: `os.clock_gettime`.
#[test]
fn the_wall_clock_is_the_systems_calendar() {
    let wall = Host.os().clock_gettime(WallClockId::Realtime);
    let system = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("after 1970");
    let system = WallTime::from_unix_nanos(i64::try_from(system.as_nanos()).expect("before 2262"));
    assert!(wall.saturating_since(system).max(system.saturating_since(wall)) < Duration::from_millis(1), "{wall} against {system}");
    let tai = Host.os().clock_gettime(WallClockId::Tai);
    assert!(tai >= wall, "TAI is UTC plus the leap seconds the kernel was given");
    assert!(parts! {}.os().clock_gettime(WallClockId::Realtime).saturating_since(wall) < Duration::from_secs(1));
}

/// A process clock defined outside the host crate: the system clock, under its own name, so
/// `Host<WallClock>` is a production world on it.
#[derive(Clone, Copy, Debug, Default)]
struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Timestamp {
        SystemClock.now()
    }

    fn sleep_by_async(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        SystemClock.sleep_by_async(t)
    }

    fn sleep_by(&self, t: Timestamp) {
        SystemClock.sleep_by(t);
    }
}

impl Spawn for WallClock {
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T> {
        ClockJoin::new(thread::spawn(f))
    }
}

impl ProcessClock for WallClock {
    fn process() -> &'static Self {
        &WallClock
    }
}

#[test]
fn a_process_clock_from_another_crate_drives_host() {
    let w: Host<WallClock> = Host::default();
    let before = SystemClock.now();
    assert!(w.clock().now() >= before);
    assert_eq!(format!("{w:?}"), "Host<WallClock>");
}

/// Times `wait` from a world on a manual clock set at `start`, given a deadline 100 ms ahead on
/// that clock.
fn real_wait(start: &str, wait: impl FnOnce(&Parts<ManualClock>, Timestamp)) -> Duration {
    let w = parts! { clock: ManualClock::at(start) };
    let deadline = w.clock().now() + Duration::from_millis(100);
    let began = Instant::now();
    wait(&w, deadline);
    began.elapsed()
}

#[test]
fn the_system_calls_read_a_deadline_on_the_worlds_clock() {
    for start in ["2020-01-01T00:00:00Z", "2030-01-01T00:00:00Z"] {
        let word = AtomicU32::new(7);
        let futex = real_wait(start, |w, deadline| assert_eq!(w.os().futex_wait(&word, 7, Some(deadline)), WaitResult::TimedOut));
        assert!(futex >= Duration::from_millis(100) && futex < Duration::from_secs(2), "{start}: futex_wait waited {futex:?}");

        let (a, _b) = Host.os().unix_pair().expect("a pair");
        let poll = real_wait(start, |w, deadline| {
            let mut fds = [PollFd::new(&a, PollFlags::IN)];
            assert_eq!(w.os().poll(&mut fds, Some(deadline)).expect("poll"), 0);
        });
        assert!(poll >= Duration::from_millis(100) && poll < Duration::from_secs(2), "{start}: poll waited {poll:?}");
    }
}
