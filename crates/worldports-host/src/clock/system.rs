//! `SystemClock`: the system's monotonic clock from a process anchor, with one timer thread for
//! every `sleep_by_async` in the process, and the processor's cycle counter.

use core::{
    cmp, mem,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use std::{
    collections::BinaryHeap,
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
    task::Waker,
    thread,
    time::Instant,
};

use worldports::{Clock, TickRate, TickRateError, Ticks, Timestamp};

use super::{ProcessClock, counter};
use crate::linux::os::monotonic_now;

/// The system's clock: what [`Host`](struct@crate::Host) reads by default. Zero-sized.
///
/// **`now` never steps.** It is the time since the process's anchor, its first read of the
/// clock, measured on `CLOCK_MONOTONIC`: NTP slews it, and neither an operator's `date -s` nor an
/// NTP step moves it. So a deadline computed once (`now + 3 s`) means the same instant to every
/// wait it is passed to. `CLOCK_MONOTONIC` stops while the machine is suspended, so a timeout set
/// before a suspend still has its time after the resume. The calendar time is not this clock's:
/// read it with `os.clock_gettime(WallClockId::Realtime)`.
///
/// **A `Timestamp` never leaves its process.** Each process anchors its own clock, a parent and
/// its fork-server worker included, so a deadline for another process travels as a `Duration`.
///
/// **The cycle counter.** [`ticks`](Clock::ticks) is one `rdtsc` (`CNTVCT_EL0` on `AArch64`), and
/// [`tick_rate`](Clock::tick_rate) discovers the machine's facts at its first call (whether the
/// counter is invariant, whether the kernel's clocksource is `tsc`, and the rate: the perf page's
/// conversion when the process may open a self-monitoring event, otherwise a bracketed paired read
/// against `CLOCK_MONOTONIC_RAW` over a 10 ms window), keeps them, and checks on every call whether
/// the counter is disabled for the calling thread.
///
/// **The timer thread.** `sleep_by_async` has no `std` equivalent. The first sleep that has to
/// wait starts one thread for the whole process, `worldports-timer` (shown as `worldports-time`
/// by `ps` and `top`, which cut thread names at 15 bytes), and every sleep is woken from it, so it
/// works on any executor.
///
/// - **After `fork`,** the child has no timer thread, and a `sleep_by_async` in the child that has
///   to wait never ends; `sleep_by` is unaffected.
/// - **It is not tokio's timer,** so tokio's paused time (`time::pause`, `start_paused`) neither
///   moves it nor waits for it; `TokioClock` sleeps on tokio's timer.
///
/// # Panics
///
/// The first `sleep_by_async` that has to wait panics when the process cannot start the timer
/// thread (the system's thread limit is reached): without it no sleep could ever end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SystemClock;

const _: () = assert!(size_of::<SystemClock>() == 0);

impl Clock for SystemClock {
    #[inline]
    fn now(&self) -> Timestamp {
        let since = Instant::now().saturating_duration_since(anchor());
        Timestamp::from_nanos(u64::try_from(since.as_nanos()).unwrap_or(u64::MAX))
    }

    #[inline]
    fn sleep_by(&self, deadline: Timestamp) {
        let at = instant(deadline);
        loop {
            let now = Instant::now();
            if now >= at {
                return;
            }
            thread::sleep(at - now);
        }
    }

    /// Returns a future that ends when the monotonic clock reaches `deadline`.
    ///
    /// It is served by the process's `worldports-timer` thread, started by the first sleep that
    /// has to wait. That thread does not survive `fork`, and it is not tokio's timer, so tokio's
    /// paused time does not apply to it; see [`SystemClock`].
    ///
    /// # Panics
    ///
    /// The first sleep that has to wait panics when the process cannot start the timer thread.
    #[inline]
    fn sleep_by_async(&self, deadline: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        Sleep { at: instant(deadline), slot: None }
    }

    /// Returns the instant at which `CLOCK_MONOTONIC` read `nanos`, or `None` for one before the
    /// process first read this clock.
    ///
    /// `now` is that kernel clock too, less the process's anchor. The anchor's own reading of it
    /// is taken once, at the first call, between two reads of this clock: every answer is off by
    /// the same amount, at most half the time between those two.
    #[inline]
    fn at_monotonic(&self, nanos: u64) -> Option<Timestamp> {
        nanos.checked_sub(anchor_monotonic()).map(Timestamp::from_nanos)
    }

    #[inline(always)]
    fn ticks(&self) -> Ticks {
        counter::ticks()
    }

    #[inline(always)]
    fn ticks_ordered(&self) -> Ticks {
        counter::ticks_ordered()
    }

    #[inline]
    fn tick_rate(&self) -> Result<TickRate, TickRateError> {
        counter::tick_rate()
    }
}

impl ProcessClock for SystemClock {
    #[inline]
    fn process() -> &'static Self {
        &SystemClock
    }
}

/// The process's anchor: the monotonic instant of its first read of this clock.
#[inline]
fn anchor() -> Instant {
    static ANCHOR: OnceLock<Instant> = OnceLock::new();
    *ANCHOR.get_or_init(Instant::now)
}

/// What `CLOCK_MONOTONIC` read at [`anchor`], in nanoseconds. `Instant` does not give up its
/// reading, so one is taken between two reads of this clock, and the tightest of a few tries kept.
#[inline]
fn anchor_monotonic() -> u64 {
    static READING: OnceLock<u64> = OnceLock::new();
    *READING.get_or_init(|| {
        let bracketed = || {
            let before = SystemClock.now();
            let reading = monotonic_nanos();
            let width = SystemClock.now().saturating_since(before);
            (width, reading.saturating_sub((before + width / 2).as_nanos()))
        };
        (0..16).map(|_| bracketed()).min().map_or(0, |(_, anchor)| anchor)
    })
}

/// The kernel's `CLOCK_MONOTONIC` now, in nanoseconds.
fn monotonic_nanos() -> u64 {
    let now = monotonic_now();
    let (secs, nanos) = (u64::try_from(now.tv_sec).unwrap_or(0), u64::try_from(now.tv_nsec).unwrap_or(0));
    secs * 1_000_000_000 + nanos
}

/// The monotonic instant at which this clock reaches `t`. `Instant` counts seconds in an `i64`,
/// so adding the at most 584 years a `Timestamp` spans cannot overflow.
#[inline]
fn instant(t: Timestamp) -> Instant {
    anchor() + Duration::from_nanos(t.as_nanos())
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
