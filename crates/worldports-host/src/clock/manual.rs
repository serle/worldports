//! `ManualClock`: a clock that moves only when a test moves it.
//!
//! Design: .notes/design/WORLDPORTS.md §05

use core::{
    fmt,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::Waker,
    thread,
};

use worldports::{Clock, ClockJoin, Spawn, Timestamp};

/// A clock a test moves by hand, never by reading the wall: composed into a world with
/// `parts! { clock: .. }`.
///
/// `now` reads a shared instant; [`advance`](Self::advance) and
/// [`advance_to`](Self::advance_to) move it forward and wake every `block_until` and
/// `sleep_until` whose deadline has passed. Clones share one timeline, so the clone the program
/// holds and the test's own agree.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::prelude::*;
/// use worldports_host::ManualClock;
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let program = clock.clone();
/// clock.advance(Duration::from_secs(90));
/// assert_eq!(program.now().to_string(), "2026-12-09T14:31:30Z");
/// ```
///
/// **It does not track threads.** An advance does not wait for a worker to reach its next
/// wait. If a test advances by one second while a spawned worker has not yet reached its
/// `block_until(now + 500 ms)`, the worker registers its deadline after the advance and waits
/// for the next one. A test that needs "advance, then wait until every thread has parked or
/// finished" needs a clock that counts its threads, which a simulator provides by implementing
/// [`Clock`] itself.
#[derive(Clone)]
pub struct ManualClock(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    moved: Condvar,
}

struct State {
    now: Timestamp,
    next_id: u64,
    /// The pending `sleep_until` futures: their deadline and latest waker, by registration id.
    sleepers: BTreeMap<u64, (Timestamp, Waker)>,
}

impl ManualClock {
    /// Returns a clock reading `rfc3339`, such as `"2026-12-09T14:30:00Z"`.
    ///
    /// # Panics
    ///
    /// When the text is not an RFC 3339 instant [`Timestamp::parse_rfc3339`] reads; a test's
    /// literal is a fixed string, so a typo is reported where it is written.
    #[must_use]
    #[track_caller]
    pub fn at(rfc3339: &str) -> Self {
        match Timestamp::parse_rfc3339(rfc3339) {
            Ok(t) => Self::starting(t),
            Err(e) => panic!("ManualClock::at({rfc3339:?}): {e}"),
        }
    }

    /// Returns a clock reading `t`.
    #[must_use]
    pub fn starting(t: Timestamp) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                now: t,
                next_id: 0,
                sleepers: BTreeMap::new(),
            }),
            moved: Condvar::new(),
        }))
    }

    /// Moves the clock forward by `d`, waking every wait whose deadline has passed.
    ///
    /// # Panics
    ///
    /// When the clock would pass the year 2554, the last instant a [`Timestamp`] holds.
    #[track_caller]
    pub fn advance(&self, d: Duration) {
        let state = self.lock();
        let to = state
            .now
            .checked_add(d)
            .unwrap_or_else(|| panic!("ManualClock::advance({d:?}) from {} passes the year 2554", state.now));
        self.move_to(state, to);
    }

    /// Moves the clock forward to `t`, waking every wait whose deadline has passed. A `t` at or
    /// before the current instant leaves the clock where it is: it never runs backwards.
    pub fn advance_to(&self, t: Timestamp) {
        let state = self.lock();
        if t > state.now {
            self.move_to(state, t);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is a few plain fields, each written whole: a panic elsewhere cannot leave it
        // half-updated, so a poisoned lock is still a valid one.
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn move_to(&self, mut state: MutexGuard<'_, State>, to: Timestamp) {
        state.now = to;
        let due: Vec<u64> = state.sleepers.iter().filter(|(_, (at, _))| *at <= to).map(|(id, _)| *id).collect();
        let wakers: Vec<Waker> = due.iter().filter_map(|id| state.sleepers.remove(id)).map(|(_, w)| w).collect();
        drop(state);
        self.0.moved.notify_all();
        for waker in wakers {
            waker.wake();
        }
    }
}

impl fmt::Debug for ManualClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ManualClock({})", self.now())
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        self.lock().now
    }

    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        Sleep { clock: self.clone(), at: t, id: None }
    }

    fn block_until(&self, t: Timestamp) {
        let mut state = self.lock();
        while state.now < t {
            state = self.0.moved.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Spawn for ManualClock {
    /// Starts a thread with `std::thread::spawn`; the clock does not track it.
    ///
    /// # Panics
    ///
    /// When the system cannot start a thread, as `std::thread::spawn` does.
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T> {
        ClockJoin::new(thread::spawn(f))
    }
}

struct Sleep {
    clock: ManualClock,
    at: Timestamp,
    /// The registration in `sleepers`, once the first poll found the deadline ahead.
    id: Option<u64>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = &mut *self;
        let mut state = this.clock.lock();
        if state.now >= this.at {
            if let Some(id) = this.id.take() {
                state.sleepers.remove(&id);
            }
            return Poll::Ready(());
        }
        let id = *this.id.get_or_insert_with(|| {
            state.next_id += 1;
            state.next_id
        });
        state.sleepers.insert(id, (this.at, cx.waker().clone()));
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.clock.lock().sleepers.remove(&id);
        }
    }
}
