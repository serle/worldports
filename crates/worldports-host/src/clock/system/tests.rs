//! Unit tests of `SystemClock`: `now` follows the wall clock, deadlines are fixed when they are
//! set, and the timer heap's accounting of dropped sleeps. They use real time and threads, so
//! they do not run under Miri.

use core::{
    cell::Cell,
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

use super::{SystemClock, timers};
use worldports::Clock;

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
    let sleeps: Vec<_> = (0..100).map(|_| registered(clock.sleep_until(far))).collect();
    drop(sleeps);
    let (len, cancelled) = heap();
    assert_eq!(cancelled, 36);
    // Other tests may hold a few live entries of their own.
    assert!(len < 64, "the heap was compacted: {len} entries");

    // 10 dropped sleeps that come due soon leave the count when the timer thread pops them. A
    // live sleep due after them ends only once the thread has popped every earlier entry. The
    // 200 ms gives the registrations time to finish before the timer reaches them.
    let soon = clock.now() + Duration::from_millis(200);
    drop((0..10).map(|_| registered(clock.sleep_until(soon))).collect::<Vec<_>>());
    assert_eq!(heap().1, 46);
    block_on(clock.sleep_until(soon + Duration::from_millis(20)));
    assert_eq!(heap().1, 36, "each popped dropped entry leaves the count");
}

// A re-poll before the deadline stays pending, and the timer wakes the waker of the latest poll,
// as an executor that moves a task between threads requires.
#[test]
#[cfg_attr(miri, ignore = "reads the real clocks")]
fn a_re_poll_stays_pending_and_the_latest_waker_is_woken() {
    let clock = SystemClock;
    let (first, latest) = (Arc::new(Count(AtomicUsize::new(0))), Arc::new(Count(AtomicUsize::new(0))));
    let mut sleep = pin!(clock.sleep_until(clock.now() + Duration::from_millis(20)));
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
