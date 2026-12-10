//! `BenchClock`: a hand-moved clock built from the contract alone.

use std::{
    future::Future,
    panic::{self, AssertUnwindSafe},
    pin::Pin,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use worldports::{Clock, ClockJoin, Spawn, Timestamp};

/// A clock that moves only when the test moves it, shared by every clone.
#[derive(Clone, Debug)]
pub struct BenchClock(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    moved: Condvar,
}

#[derive(Debug)]
struct State {
    now: Timestamp,
    sleepers: Vec<(Timestamp, Waker)>,
}

impl BenchClock {
    /// Returns a clock reading `rfc3339`.
    ///
    /// # Panics
    ///
    /// When `rfc3339` is not an RFC 3339 instant in UTC: a test's constant.
    #[must_use]
    pub fn at(rfc3339: &str) -> Self {
        let now = Timestamp::parse_rfc3339(rfc3339).unwrap_or_else(|e| panic!("BenchClock::at({rfc3339:?}): {e}"));
        Self(Arc::new(Shared {
            state: Mutex::new(State { now, sleepers: Vec::new() }),
            moved: Condvar::new(),
        }))
    }

    /// Moves the clock forward by `d`, waking every sleeper whose instant it reaches.
    pub fn advance(&self, d: Duration) {
        let mut state = self.state();
        state.now += d;
        let now = state.now;
        let (due, waiting) = state.sleepers.drain(..).partition::<Vec<_>, _>(|(t, _)| *t <= now);
        state.sleepers = waiting;
        drop(state);
        due.into_iter().for_each(|(_, waker)| waker.wake());
        self.0.moved.notify_all();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Clock for BenchClock {
    fn now(&self) -> Timestamp {
        self.state().now
    }

    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        Sleep { clock: self.clone(), until: t }
    }

    fn block_until(&self, t: Timestamp) {
        let mut state = self.state();
        while state.now < t {
            state = self.0.moved.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Runs each task itself, when it is joined, on the joining thread: no thread is started. It is
/// the door a simulator uses to join a task it schedules itself, [`ClockJoin::with_join`]. A task
/// that waits for its starter to move first would never run; the bench's tests start none.
impl Spawn for BenchClock {
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T> {
        ClockJoin::with_join(move || panic::catch_unwind(AssertUnwindSafe(f)))
    }
}

/// A sleep on a [`BenchClock`]: ready once the clock reaches its instant.
struct Sleep {
    clock: BenchClock,
    until: Timestamp,
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.clock.state();
        if state.now >= self.until {
            return Poll::Ready(());
        }
        state.sleepers.push((self.until, cx.waker().clone()));
        Poll::Pending
    }
}
