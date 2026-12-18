//! `ManualClock`: a clock that moves only when a test moves it.

use core::{
    fmt,
    pin::Pin,
    ptr,
    task::{Context, Poll},
    time::Duration,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::Waker,
};

use worldports::{Clock, Scheduler, Timestamp, WallTime, scheduler};

/// A clock a test moves by hand, never by reading the wall: composed into a world with
/// `parts! { clock: .. }`.
///
/// `now` reads a shared instant; [`advance`](Self::advance) and
/// [`advance_to`](Self::advance_to) move it forward and wake every `sleep_by` and
/// `sleep_by_async` whose deadline has passed. Clones share one timeline, so the clone the
/// program holds and the test's own agree. Never advanced, it is the clock that does nothing.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::{Timestamp, prelude::*};
/// use worldports_host::ManualClock;
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let program = clock.clone();
/// clock.advance(Duration::from_secs(90));
/// assert_eq!(program.now(), Timestamp::ZERO + Duration::from_secs(90));
/// assert_eq!(clock.wall_anchor().to_string(), "2026-12-09T14:30:00.000000000Z");
/// ```
///
/// **It does not track threads.** An advance does not wait for a worker to reach its next
/// wait. If a test advances by one second while a spawned worker has not yet reached its
/// `sleep_by(now + 500 ms)`, the worker registers its deadline after the advance and waits
/// for the next one. A test that needs "advance, then wait until every thread has parked or
/// finished" needs a scheduler that sees every thread: a simulator's, below.
///
/// **Under a simulator.** On a thread with a [`Scheduler`] (installed by
/// [`set_scheduler`](worldports::set_scheduler)), `now` is a scheduling point and `sleep_by`
/// blocks in the scheduler, not on the clock's own condition variable, until an advance passes
/// its deadline. The clock keeps the scheduler of each thread that waits, so an advance from any
/// thread, one with no scheduler included, wakes the sleepers through
/// [`advanced`](Scheduler::advanced). A simulated `Threads` opts the clock in with
/// `impl Scheduled<SimThreads> for ManualClock {}` once it installs the hook on every thread it
/// runs. Without a hook, nothing changes.
#[derive(Clone)]
pub struct ManualClock(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    moved: Condvar,
}

struct State {
    now: Timestamp,
    /// The calendar time the test set the clock's anchor to.
    wall: WallTime,
    next_id: u64,
    /// The pending `sleep_by_async` futures: their deadline and latest waker, by registration id.
    sleepers: BTreeMap<u64, (Timestamp, Waker)>,
    /// The schedulers of the threads blocked in `sleep_by` through one, each with how many of its
    /// threads are blocked: an advance wakes them, whichever thread advances.
    hooks: Vec<(&'static dyn Scheduler, usize)>,
}

impl ManualClock {
    /// Returns a clock at its anchor, [`Timestamp::ZERO`], whose anchor is the calendar time
    /// `rfc3339` (`"2026-12-09T14:30:00Z"`): the start a test's wall model reads from
    /// [`wall_anchor`](Self::wall_anchor).
    ///
    /// # Panics
    ///
    /// When the text is not an RFC 3339 time [`WallTime::parse_rfc3339`] reads; a test's literal
    /// is a fixed string, so a typo is reported where it is written.
    #[must_use]
    #[track_caller]
    pub fn at(rfc3339: &str) -> Self {
        match WallTime::parse_rfc3339(rfc3339) {
            Ok(wall) => Self::new(Timestamp::ZERO, wall),
            Err(e) => panic!("ManualClock::at({rfc3339:?}): {e}"),
        }
    }

    /// Returns a clock reading `t`, whose anchor is the Unix epoch.
    #[must_use]
    pub fn starting(t: Timestamp) -> Self {
        Self::new(t, WallTime::EPOCH)
    }

    /// Returns the calendar time of the clock's anchor, as [`at`](Self::at) set it.
    #[must_use]
    pub fn wall_anchor(&self) -> WallTime {
        self.lock().wall
    }

    fn new(t: Timestamp, wall: WallTime) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                now: t,
                wall,
                next_id: 0,
                sleepers: BTreeMap::new(),
                hooks: Vec::new(),
            }),
            moved: Condvar::new(),
        }))
    }

    /// Moves the clock forward by `d`, waking every wait whose deadline has passed.
    ///
    /// # Panics
    ///
    /// When the clock would pass 584 years after its anchor, the last instant a [`Timestamp`]
    /// holds.
    #[track_caller]
    pub fn advance(&self, d: Duration) {
        let state = self.lock();
        let to = state
            .now
            .checked_add(d)
            .unwrap_or_else(|| panic!("ManualClock::advance({d:?}) from {} passes the last instant a Timestamp holds", state.now));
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
        let hooks: Vec<&'static dyn Scheduler> = state.hooks.iter().map(|&(s, _)| s).collect();
        drop(state);
        self.0.moved.notify_all();
        for waker in wakers {
            waker.wake();
        }
        for hook in hooks {
            hook.advanced(to);
        }
    }

    /// Blocks this thread in `hook` until the clock reaches `deadline`, keeping the hook while it
    /// waits so an advance from any thread wakes it.
    fn block_in(&self, hook: &'static dyn Scheduler, deadline: Timestamp) {
        let _kept = KeptHook::new(self, hook);
        hook.block(deadline, &|| self.lock().now >= deadline);
    }
}

/// A scheduler kept by the clock while one of its threads waits in it: given back on drop, an
/// unwind out of the scheduler's `block` included.
///
/// A kept scheduler is known by its whole pointer, address and type, so two zero-sized
/// schedulers of different types that share an address stay two. One scheduler seen through two
/// copies of its type's table stays two entries too, which costs it one extra `advanced`.
struct KeptHook<'a> {
    clock: &'a ManualClock,
    hook: &'static dyn Scheduler,
}

impl<'a> KeptHook<'a> {
    fn new(clock: &'a ManualClock, hook: &'static dyn Scheduler) -> Self {
        let mut state = clock.lock();
        match state.hooks.iter_mut().find(|(s, _)| ptr::eq(*s, hook)) {
            Some((_, waiting)) => *waiting += 1,
            None => state.hooks.push((hook, 1)),
        }
        Self { clock, hook }
    }
}

impl Drop for KeptHook<'_> {
    fn drop(&mut self) {
        let mut state = self.clock.lock();
        if let Some(at) = state.hooks.iter().position(|(s, _)| ptr::eq(*s, self.hook)) {
            state.hooks[at].1 -= 1;
            if state.hooks[at].1 == 0 {
                state.hooks.swap_remove(at);
            }
        }
    }
}

impl fmt::Debug for ManualClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Formatting is no scheduling point, so it reads the instant without the hook.
        write!(f, "ManualClock({})", self.lock().now)
    }
}

impl Clock for ManualClock {
    /// Reads the clock; on a thread with a [`Scheduler`], after a scheduling point.
    fn now(&self) -> Timestamp {
        if let Some(s) = scheduler() {
            s.point();
        }
        self.lock().now
    }

    /// Waits until the clock reaches `deadline`; on a thread with a [`Scheduler`], blocked in it
    /// rather than on the clock's own condition variable.
    fn sleep_by(&self, deadline: Timestamp) {
        if let Some(s) = scheduler() {
            self.block_in(s, deadline);
            return;
        }
        let mut state = self.lock();
        while state.now < deadline {
            state = self.0.moved.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn sleep_by_async(&self, deadline: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        Sleep {
            clock: self.clone(),
            at: deadline,
            id: None,
        }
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
