//! Unit tests of `SystemClock`: `now` follows the wall clock, deadlines are fixed when they are
//! set, and the timer heap's accounting of dropped sleeps. They use real time and threads, so
//! they do not run under Miri.

use core::{
    cell::Cell,
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
    time::Duration,
};
use std::{
    sync::{Arc, PoisonError},
    task::Wake,
    thread,
    time::Instant,
};

use super::{SystemClock, timers};
use crate::Clock;

thread_local! {
    /// How far a test has stepped this thread's wall clock forward.
    static STEP: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// The step the calling thread's wall clock has been moved by.
pub(super) fn step() -> Duration {
    STEP.get()
}

/// Steps the calling thread's wall clock forward by `d`, as `date -s` or an NTP step would.
fn step_wall_clock(d: Duration) {
    STEP.set(STEP.get() + d);
}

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

// A `now` computed as "the wall time at the first read plus the monotonic time since" never sees
// a step after that first read: the second read below would be a few microseconds after the
// first, not an hour. Reading `SystemTime::now()` on every call sees it.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn now_follows_a_step_of_the_wall_clock() {
    let clock = SystemClock;
    let before = clock.now();
    step_wall_clock(Duration::from_secs(3600));
    let after = clock.now();
    assert!(after.saturating_since(before) >= Duration::from_secs(3600), "{before} then {after}");
}

// A deadline is turned into real time to wait when it is set. A step after that does not move
// it: the sleep below is set 50 ms ahead, then the wall clock jumps an hour, and the sleep still
// lasts 50 ms of real time instead of ending at once.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn a_deadline_is_fixed_in_real_time_when_it_is_set() {
    let clock = SystemClock;
    let start = Instant::now();
    let sleep = clock.sleep_until(clock.now() + Duration::from_millis(50));
    step_wall_clock(Duration::from_secs(3600));
    block_on(sleep);
    assert!(start.elapsed() >= Duration::from_millis(50), "the step ended the sleep early");

    // After the step, a deadline on the stepped clock is still a short real wait, not an hour.
    let start = Instant::now();
    clock.block_until(clock.now() + Duration::from_millis(5));
    block_on(clock.sleep_until(clock.now() + Duration::from_millis(5)));
    assert!(start.elapsed() < Duration::from_secs(60));
}

/// Polls a sleep once, so it registers with the timer thread, then drops it.
fn register_then_drop(f: impl Future<Output = ()>) {
    let mut f = pin!(f);
    assert_eq!(f.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Pending);
}

/// Returns the timer heap's length and its count of dropped entries.
fn heap() -> (usize, usize) {
    let g = timers().heap.lock().unwrap_or_else(PoisonError::into_inner);
    (g.due.len(), g.cancelled)
}

// The only test here that drops a registered sleep, so the counts below are this test's alone;
// the other tests may add live entries.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn dropped_sleeps_are_counted_until_they_leave_the_heap() {
    let clock = SystemClock;

    // 100 dropped sleeps an hour away: at the 64th drop, dropped entries are half the heap, and
    // the heap is compacted; the 36 dropped after it stay counted.
    let far = clock.now() + Duration::from_secs(3600);
    for _ in 0..100 {
        register_then_drop(clock.sleep_until(far));
    }
    let (len, cancelled) = heap();
    assert_eq!(cancelled, 36);
    assert!(len < 64, "the heap was compacted: {len} entries");

    // 10 dropped sleeps that come due soon leave the count when the timer thread pops them. A
    // live sleep due after them ends only once the thread has popped every earlier entry.
    let soon = clock.now() + Duration::from_millis(10);
    for _ in 0..10 {
        register_then_drop(clock.sleep_until(soon));
    }
    assert_eq!(heap().1, 46);
    block_on(clock.sleep_until(soon + Duration::from_millis(20)));
    assert_eq!(heap().1, 36, "each popped dropped entry leaves the count");
}
