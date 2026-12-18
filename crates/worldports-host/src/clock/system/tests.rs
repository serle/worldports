//! Unit tests of `SystemClock`: `now` is step-free, deadlines are monotonic instants, and the
//! timer heap's accounting of dropped sleeps. They use real time and threads, so they do not run
//! under Miri.

use core::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll, Waker},
    time::Duration,
};
use std::{
    sync::{
        Arc, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    task::Wake,
    thread,
    time::Instant,
};

use super::{SystemClock, instant, monotonic_nanos, timers};
use worldports::{Clock, Timestamp};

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

// `now` is the monotonic time since the process's anchor: it never runs backwards, and it
// moves with real time.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn now_is_the_monotonic_time_since_the_anchor() {
    let clock = SystemClock;
    let before = clock.now();
    let real = Instant::now();
    thread::sleep(Duration::from_millis(20));
    let after = clock.now();
    let moved = after.saturating_since(before);
    assert!(moved >= Duration::from_millis(20) && moved <= real.elapsed() + Duration::from_millis(1), "{before} then {after}");
    assert_eq!(instant(before) + moved, instant(after));
}

// A reading of the kernel's monotonic clock lands where `now` was when it was taken: between the
// reads around it, give or take the anchor's own reading. The spans between readings are exact,
// and one from before the anchor has no instant.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn a_monotonic_reading_is_the_instant_it_was_taken() {
    /// The most the anchor's reading may be off, on a machine that preempted each try at it.
    const OFF: Duration = Duration::from_millis(1);
    let clock = SystemClock;
    let before = clock.now();
    let reading = monotonic_nanos();
    let after = clock.now();
    let at = clock.at_monotonic(reading).expect("after the anchor");
    assert!(at + OFF >= before && at <= after + OFF, "{before}, {at}, {after}");
    assert_eq!(clock.at_monotonic(reading + 250), Some(at + Duration::from_nanos(250)));
    assert_eq!(clock.at_monotonic(0), None, "the machine's boot");
}

// A deadline is an instant on the monotonic clock: a sleep to it lasts the time between now
// and it, and a deadline already passed does not wait.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn a_deadline_is_an_instant_on_the_monotonic_clock() {
    let clock = SystemClock;
    let start = Instant::now();
    block_on(clock.sleep_by_async(clock.now() + Duration::from_millis(50)));
    assert!(start.elapsed() >= Duration::from_millis(50));

    let start = Instant::now();
    clock.sleep_by(clock.now() + Duration::from_millis(5));
    clock.sleep_by(Timestamp::ZERO);
    block_on(clock.sleep_by_async(Timestamp::ZERO));
    assert!(start.elapsed() < Duration::from_secs(60));
}

/// Polls a sleep once, so it registers with the timer thread, and returns it still pending.
fn registered(f: impl Future<Output = ()> + Send + 'static) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    let mut f: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(f);
    assert_eq!(f.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Pending);
    f
}

/// Counts its wakes.
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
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

    // 100 sleeps an hour away, all registered, then dropped one by one: at the 64th drop,
    // dropped entries are more than half the heap, and it is compacted to the 36 still live,
    // which are then dropped and stay counted.
    let far = clock.now() + Duration::from_secs(3600);
    let sleeps: Vec<_> = (0..100).map(|_| registered(clock.sleep_by_async(far))).collect();
    drop(sleeps);
    let (len, cancelled) = heap();
    assert_eq!(cancelled, 36);
    // Other tests may hold a few live entries of their own.
    assert!(len < 64, "the heap was compacted: {len} entries");

    // 10 dropped sleeps that come due soon leave the count when the timer thread pops them. A
    // live sleep due after them ends only once the thread has popped every earlier entry. The
    // 200 ms gives the registrations time to finish before the timer reaches them.
    let soon = clock.now() + Duration::from_millis(200);
    drop((0..10).map(|_| registered(clock.sleep_by_async(soon))).collect::<Vec<_>>());
    assert_eq!(heap().1, 46);
    block_on(clock.sleep_by_async(soon + Duration::from_millis(20)));
    assert_eq!(heap().1, 36, "each popped dropped entry leaves the count");
}

// A re-poll before the deadline stays pending, and the timer wakes the waker of the latest poll,
// as an executor that moves a task between threads requires.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn a_re_poll_stays_pending_and_the_latest_waker_is_woken() {
    let clock = SystemClock;
    let (first, latest) = (Arc::new(Count(AtomicUsize::new(0))), Arc::new(Count(AtomicUsize::new(0))));
    let mut sleep = pin!(clock.sleep_by_async(clock.now() + Duration::from_millis(20)));
    assert_eq!(sleep.as_mut().poll(&mut Context::from_waker(&Waker::from(Arc::clone(&first)))), Poll::Pending);
    let waker = Waker::from(Arc::clone(&latest));
    assert_eq!(sleep.as_mut().poll(&mut Context::from_waker(&waker)), Poll::Pending);

    let give_up = Instant::now() + Duration::from_secs(10);
    while latest.0.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < give_up, "the latest waker was never woken");
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(first.0.load(Ordering::SeqCst), 0, "the replaced waker is not woken");
    assert_eq!(sleep.as_mut().poll(&mut Context::from_waker(&waker)), Poll::Ready(()));
}
