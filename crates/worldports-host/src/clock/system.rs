//! `SystemClock`: the system's clock, with one timer thread for every `sleep_until` in the process.
//!
//! Design: .notes/design/WORLDPORTS.md §05

use core::{
    cmp, mem,
    pin::Pin,
    task::{Context, Poll},
};
use std::{
    collections::BinaryHeap,
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
    task::Waker,
    thread,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use worldports::{Clock, ClockJoin, Spawn, Timestamp};

use super::ProcessClock;

/// The system's clock: what [`Host`](struct@crate::Host) reads by default. Zero-sized.
///
/// `now` is the wall clock, `SystemTime::now()`, read on every call. It follows every step of
/// the system's time: an operator's `date -s`, an NTP step, the jump after a suspend or a paused
/// VM. So two reads can go backwards, and a duration between two reads is only as good as the
/// system's time between them. An instant before 1970 reads as [`Timestamp::EPOCH`].
///
/// A deadline, `sleep_until(t)` or `block_until(t)`, is turned into "this much real time from
/// now", `t - now()`, when the call is made, and waited on the monotonic clock. A later step does
/// not move it, and time spent suspended does not count toward it, so a wait across a suspend
/// ends later on the wall clock than `t`. `block_until` is `std::thread::sleep`.
///
/// **The timer thread.** The async `sleep_until` has no `std` equivalent. The first sleep that
/// has to wait starts one thread for the whole process, `worldports-timer` (shown as
/// `worldports-time` by `ps` and `top`, which cut thread names at 15 bytes), and every sleep is
/// woken from it, so it works on any executor.
///
/// - **After `fork`,** the child has no timer thread, and a `sleep_until` in the child that has
///   to wait never ends; `block_until` is unaffected.
/// - **It is not tokio's timer,** so tokio's paused time (`time::pause`, `start_paused`) neither
///   moves it nor waits for it; `TokioClock` sleeps on tokio's timer.
///
/// # Panics
///
/// The first `sleep_until` that has to wait panics when the process cannot start the timer thread
/// (the system's thread limit is reached): without it no sleep could ever end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SystemClock;

impl Clock for SystemClock {
    #[inline]
    fn now(&self) -> Timestamp {
        stamp(wall())
    }

    /// Returns a future that ends after the real time from now until `t`, fixed when it is called.
    ///
    /// It is served by the process's `worldports-timer` thread, started by the first sleep that
    /// has to wait. That thread does not survive `fork`, and it is not tokio's timer, so tokio's
    /// paused time does not apply to it; see [`SystemClock`].
    ///
    /// # Panics
    ///
    /// The first sleep that has to wait panics when the process cannot start the timer thread.
    #[inline]
    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        Sleep { at: deadline(t), slot: None }
    }

    #[inline]
    fn block_until(&self, t: Timestamp) {
        let at = deadline(t);
        loop {
            let now = Instant::now();
            if now >= at {
                return;
            }
            thread::sleep(at - now);
        }
    }
}

impl Spawn for SystemClock {
    /// Starts a thread with `std::thread::spawn`.
    ///
    /// # Panics
    ///
    /// When the system cannot start a thread, as `std::thread::spawn` does.
    #[inline]
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T> {
        ClockJoin::new(thread::spawn(f))
    }
}

impl ProcessClock for SystemClock {
    #[inline]
    fn process() -> &'static Self {
        &SystemClock
    }
}

/// The wall clock. A test moves it by a step to check that `now` follows it.
#[inline]
fn wall() -> SystemTime {
    let now = SystemTime::now();
    #[cfg(test)]
    let now = now + tests::step();
    now
}

/// The wall time `w` as a timestamp, clamped to the epoch and to the year 2554.
#[inline]
fn stamp(w: SystemTime) -> Timestamp {
    w.duration_since(UNIX_EPOCH)
        .map_or(Timestamp::EPOCH, |d| Timestamp::from_nanos(u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)))
}

/// The monotonic instant at which this clock reaches `t`, judged now: the wall time still to go,
/// counted from the monotonic clock's present.
fn deadline(t: Timestamp) -> Instant {
    // The wall clock is read first, so the span is never shorter than the time still to go.
    let left = t.saturating_since(stamp(wall()));
    // `Instant` counts seconds in an `i64`, so adding at most the 584 years a `Timestamp` spans
    // cannot overflow.
    Instant::now() + left
}

/// One sleep's registration: its latest waker, and whether it fired or was dropped.
struct Slot {
    waker: Mutex<Option<Waker>>,
    state: AtomicU8,
}

const PENDING: u8 = 0;
const FIRED: u8 = 1;
const CANCELLED: u8 = 2;

/// A heap entry: deadline, registration order (to break ties), and the sleep's slot.
struct Due(Instant, u64, Arc<Slot>);

impl PartialEq for Due {
    fn eq(&self, o: &Self) -> bool {
        (self.0, self.1) == (o.0, o.1)
    }
}
impl Eq for Due {}
impl PartialOrd for Due {
    fn partial_cmp(&self, o: &Self) -> Option<cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Due {
    fn cmp(&self, o: &Self) -> cmp::Ordering {
        // Reversed: `BinaryHeap` is a max-heap, and the earliest deadline must come out first.
        (o.0, o.1).cmp(&(self.0, self.1))
    }
}

struct Heap {
    due: BinaryHeap<Due>,
    seq: u64,
    /// Entries in `due` whose sleep was dropped before it fired.
    cancelled: usize,
}

struct Timers {
    heap: Mutex<Heap>,
    cv: Condvar,
}

// A re-poll updates its entry's waker in place; a dropped sleep marks its entry cancelled, and
// the heap is compacted once cancelled entries are half of it, so it holds at most twice the
// live sleeps.
fn timers() -> &'static Timers {
    static TIMERS: OnceLock<Timers> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let t = TIMERS.get_or_init(|| Timers {
        heap: Mutex::new(Heap {
            due: BinaryHeap::new(),
            seq: 0,
            cancelled: 0,
        }),
        cv: Condvar::new(),
    });
    STARTED.get_or_init(|| {
        thread::Builder::new()
            .name("worldports-timer".into())
            .spawn(move || run_timers(t))
            .map(drop)
            .expect("the timer thread starts: without it no sleep could ever end");
    });
    t
}

fn run_timers(t: &'static Timers) {
    let mut g = t.heap.lock().unwrap_or_else(PoisonError::into_inner);
    let mut fired: Vec<Arc<Slot>> = Vec::new();
    loop {
        let now = Instant::now();
        while g.due.peek().is_some_and(|d| d.0 <= now) {
            let Due(_, _, slot) = g.due.pop().expect("invariant: `peek` found an entry under the same lock");
            if slot.state.compare_exchange(PENDING, FIRED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                fired.push(slot);
            } else {
                g.cancelled -= 1;
            }
        }
        if !fired.is_empty() {
            // Wake outside the heap's lock, so a woken task that sleeps again cannot wait on it.
            drop(g);
            for slot in fired.drain(..) {
                let waker = slot.waker.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(waker) = waker {
                    waker.wake();
                }
            }
            g = t.heap.lock().unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        g = match g.due.peek().map(|d| d.0) {
            Some(next) => t.cv.wait_timeout(g, next - now).unwrap_or_else(PoisonError::into_inner).0,
            None => t.cv.wait(g).unwrap_or_else(PoisonError::into_inner),
        };
    }
}

struct Sleep {
    at: Instant,
    slot: Option<Arc<Slot>>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if let Some(slot) = &self.slot {
            if slot.state.load(Ordering::Acquire) == FIRED {
                return Poll::Ready(());
            }
            let mut w = slot.waker.lock().unwrap_or_else(PoisonError::into_inner);
            match &mut *w {
                Some(old) if old.will_wake(cx.waker()) => {}
                other => *other = Some(cx.waker().clone()),
            }
            drop(w);
            // The timer may have fired while the waker was being replaced, and taken the old one.
            return if slot.state.load(Ordering::Acquire) == FIRED { Poll::Ready(()) } else { Poll::Pending };
        }
        if Instant::now() >= self.at {
            return Poll::Ready(());
        }
        let slot = Arc::new(Slot {
            waker: Mutex::new(Some(cx.waker().clone())),
            state: AtomicU8::new(PENDING),
        });
        let t = timers();
        let mut g = t.heap.lock().unwrap_or_else(PoisonError::into_inner);
        g.seq += 1;
        let seq = g.seq;
        let earliest = g.due.peek().is_none_or(|d| self.at < d.0);
        g.due.push(Due(self.at, seq, Arc::clone(&slot)));
        drop(g);
        if earliest {
            t.cv.notify_one();
        }
        self.slot = Some(slot);
        Poll::Pending
    }
}

impl Drop for Sleep {
    // Releases the waker at once, so the heap does not keep the task alive until the deadline.
    fn drop(&mut self) {
        let Some(slot) = self.slot.take() else { return };
        drop(slot.waker.lock().unwrap_or_else(PoisonError::into_inner).take());
        let t = timers();
        let mut g = t.heap.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.state.compare_exchange(PENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            g.cancelled += 1;
            if g.cancelled >= 64 && g.cancelled * 2 >= g.due.len() {
                let live: Vec<Due> = mem::take(&mut g.due).into_vec().into_iter().filter(|d| d.2.state.load(Ordering::Acquire) != CANCELLED).collect();
                g.due = BinaryHeap::from(live);
                g.cancelled = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests;
