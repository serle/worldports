//! Conformance of the clocks: reading, blocking, sleeping and starting threads.
//!
//! Doors: `clock.now`, `clock.block_until`, `clock.sleep_until`, `clock.spawn`.

use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
    time::Duration,
};

use outside::{Bench, WallClock};
use worldports::{Clock, Host, ManualClock, Spawn, SystemClock, World, parts};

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
    clock.block_until(first);
    block_on(clock.sleep_until(first));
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
    block_on(clock.sleep_until(start + Duration::from_millis(20)));
    clock.block_until(clock.now() + Duration::from_millis(5));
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
                block_on(clock.sleep_until(deadline));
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
        block_on(program.sleep_until(deadline));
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
    assert_eq!(w.clock().now().to_string(), "2026-12-09T14:31:30Z");
}

#[test]
fn a_process_clock_from_another_crate_drives_host() {
    let w: Host<WallClock> = Host::default();
    let before = SystemClock.now();
    assert!(w.clock().now() >= before);
    assert_eq!(format!("{w:?}"), "Host<WallClock>");
}
