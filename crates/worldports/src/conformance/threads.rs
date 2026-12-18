//! The threads part's cases: spawning and joining, parking, the mutex, the condition variable,
//! the barrier, the atomics, and handles in a forked child.

use core::{cell::RefCell, num::NonZeroUsize, time::Duration};
use std::{
    boxed::Box,
    format,
    io::ErrorKind,
    panic::{AssertUnwindSafe, catch_unwind, panic_any},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread_local,
    vec::Vec,
};

use super::{
    Breach, Forker,
    case::{Case, SOON, WAIT, is_forked},
    child::in_child,
};
use crate::{AtomicOf, AtomicWord, Clock, JoinHandleOf, MutexOf, Threads, World};

/// Checks a spawned thread's value comes back through `join_by`, and that a second join answers
/// `InvalidInput`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_spawn_join<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_spawn_join", w.clock()), w.threads());
    let mut h = case.setup("threads.spawn", t.spawn("case-join", || 6050_u32))?;
    let joined = case.served("threads.join_by", t.join_by(&mut h, case.after(SOON)))?.map(|j| j.map(Result::ok));
    case.ensure(matches!(joined, Ok(Some(Some(6050)))), "threads.join_by", || format!("answered {joined:?}, not the thread's value"))?;
    let spent = case.served("threads.join", t.join(&mut h))?.map(|j| j.map(Result::ok)).map_err(|e| e.kind());
    case.ensure(spent == Err(ErrorKind::InvalidInput), "threads.join", || {
        format!("answered {spent:?} for a handle already joined, not `InvalidInput`")
    })
}

/// Checks that a 16-byte name and a name with an interior NUL are each refused with
/// `InvalidInput`, with no panic.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_spawn_long_name<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_spawn_long_name", w.clock()), w.threads());
    for name in ["sixteen-bytes-xx", "spx\0close"] {
        let answer = catch_unwind(AssertUnwindSafe(|| t.spawn(name, || ()).map(drop).map_err(|e| e.kind())));
        if matches!(answer, Ok(Err(ErrorKind::Unsupported))) {
            return Err(case.unserved("threads.spawn"));
        }
        case.ensure(matches!(answer, Ok(Err(ErrorKind::InvalidInput))), "threads.spawn", || {
            format!("answered {answer:?} for the name {name:?}, not `InvalidInput`")
        })?;
    }
    Ok(())
}

/// Checks `join_by` on a thread still running: `Ok(None)` at the deadline, and the handle still
/// joinable after.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_join_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_join_deadline", w.clock()), w.threads());
    let theirs = w.clone();
    let mut h = case.setup(
        "threads.spawn",
        t.spawn("case-parked", move || {
            theirs.threads().park_by(theirs.clock().now() + SOON);
            5912_u32
        }),
    )?;
    case.nothing_by("threads.join_by", |by| t.join_by(&mut h, by).map(|j| j.map(Result::ok)))?;
    t.unpark(&t.thread_of(&h));
    let joined = case.served("threads.join_by", t.join_by(&mut h, case.after(SOON)))?.map(|j| j.map(Result::ok));
    case.ensure(matches!(joined, Ok(Some(Some(5912)))), "threads.join_by", || {
        format!("answered {joined:?} after the deadline passed once, not the value")
    })
}

/// Runs its closure when the thread's locals are destroyed.
pub(super) struct OnExit(pub(super) RefCell<Option<Box<dyn FnOnce()>>>);

impl Drop for OnExit {
    fn drop(&mut self) {
        if let Some(f) = self.0.borrow_mut().take() {
            f();
        }
    }
}

thread_local! {
    pub(super) static ON_EXIT: OnExit = const { OnExit(RefCell::new(None)) };
}

/// Checks `join_by` on a thread whose thread-local destructor sleeps 50 ms: a 10 ms deadline
/// answers `Ok(None)` on time, and a later join answers the value.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_join_tls_destructor<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_join_tls_destructor", w.clock()), w.threads());
    let clock = w.clock();
    let mut h = case.setup(
        "threads.spawn",
        t.spawn("case-tls", move || {
            ON_EXIT.with(|e| *e.0.borrow_mut() = Some(Box::new(move || clock.sleep_by(clock.now() + Duration::from_millis(50)))));
            7_u8
        }),
    )?;
    let deadline = case.after(Duration::from_millis(10));
    let early = case.served("threads.join_by", t.join_by(&mut h, deadline))?.map(|j| j.map(Result::ok));
    let late = w.clock().now().saturating_since(deadline);
    case.ensure(matches!(early, Ok(None)), "threads.join_by", || {
        format!("answered {early:?} while the thread's destructor runs, not `Ok(None)`")
    })?;
    case.ensure(late < Duration::from_millis(40), "threads.join_by", || {
        format!("answered {late:?} after its deadline: it waited for the destructor")
    })?;
    let joined = case.served("threads.join_by", t.join_by(&mut h, case.after(SOON)))?.map(|j| j.map(Result::ok));
    case.ensure(matches!(joined, Ok(Some(Some(7)))), "threads.join_by", || {
        format!("answered {joined:?} once the destructor ended, not the value")
    })
}

/// Two threads.
pub(super) const TWO: NonZeroUsize = NonZeroUsize::new(2).expect("2 is not 0");

/// Four threads.
const FOUR: NonZeroUsize = NonZeroUsize::new(4).expect("4 is not 0");

/// The most threads a barrier counts: its count is 16 bits.
const WIDEST: NonZeroUsize = NonZeroUsize::new(65_535).expect("65,535 is not 0");

/// Checks that a thread that panics is joined as `Some(Err(payload))`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_join_panic<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_join_panic", w.clock()), w.threads());
    let mut h = case.setup("threads.spawn", t.spawn("case-panic", || -> u8 { panic_any(5912_u32) }))?;
    let joined = case.setup("threads.join_by", t.join_by(&mut h, case.after(SOON)))?;
    let payload = joined.as_ref().map(|r| r.as_ref().map_err(|p| p.downcast_ref::<u32>().copied()));
    case.ensure(matches!(payload, Some(Err(Some(5912)))), "threads.join_by", || {
        format!("answered {payload:?} for a thread that panicked with 5912")
    })
}

/// Takes any permit the calling thread holds.
fn take_permit<W: World>(w: &W) {
    let _ = w.threads().park_by(w.clock().now());
}

/// Checks that an unpark before the park makes the park answer `Some(())` at once.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_unpark_before_park<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_unpark_before_park", w.clock()), w.threads());
    take_permit(w);
    t.unpark(&t.current());
    let parked = case.at_once("threads.park_by", || t.park_by(case.after(SOON)))?;
    case.ensure(parked.is_some(), "threads.park_by", || "answered `None` after an unpark, not `Some(())`".into())
}

/// Checks that a park with no unpark answers `None` at its deadline, never early.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_park_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_park_deadline", w.clock()), w.threads());
    take_permit(w);
    case.nothing_by("threads.park_by", |by| t.park_by(by))
}

/// Holds `m` in a world thread until `release` is set or the deadline passes, and returns the
/// thread, once it holds the lock.
fn holder<W: World>(w: &W, case: &Case<W::Clock>, m: &Arc<MutexOf<W, u32>>, release: &Arc<AtomicBool>, hold: Duration) -> Result<JoinHandleOf<W, ()>, Breach> {
    let (theirs, m, release, held) = (w.clone(), Arc::clone(m), Arc::clone(release), Arc::new(AtomicBool::new(false)));
    let seen = Arc::clone(&held);
    let h = case.setup(
        "threads.spawn",
        w.threads().spawn("case-holder", move || {
            let t = theirs.threads();
            let end = theirs.clock().now() + hold;
            let g = t.lock_by(&m, end);
            seen.store(true, Ordering::SeqCst);
            while !release.load(Ordering::SeqCst) && theirs.clock().now() < end {
                t.park_by(end.min(theirs.clock().now() + Duration::from_millis(5)));
            }
            release.store(true, Ordering::SeqCst);
            drop(g);
        }),
    )?;
    let end = case.after(SOON);
    while !held.load(Ordering::SeqCst) && w.clock().now() < end {
        w.threads().yield_now();
    }
    Ok(h)
}

/// Checks a mutex held by another thread: `lock` answers `None` at once, `lock_by` at the
/// deadline; after the unlock, `Some`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_lock_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_lock_deadline", w.clock()), w.threads());
    let m = Arc::new(t.mutex(0_u32));
    let release = Arc::new(AtomicBool::new(false));
    let mut h = holder(w, &case, &m, &release, SOON)?;
    case.nothing_yet("threads.lock", || t.lock(&m).map(|g| *g))?;
    case.nothing_by("threads.lock_by", |by| t.lock_by(&m, by).map(|g| *g))?;
    release.store(true, Ordering::SeqCst);
    let after = t.lock_by(&m, case.after(SOON)).map(|g| *g);
    let _ = t.join_by(&mut h, case.after(SOON));
    case.ensure(after.is_some(), "threads.lock_by", || "answered `None` after the holder unlocked".into())
}

/// Checks a condition variable: a notified waiter answers `Some(guard)`, holding the mutex.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_condvar<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_condvar", w.clock()), w.threads());
    let shared = Arc::new((t.mutex(false), t.condvar()));
    let (theirs, notifier) = (Arc::clone(&shared), w.clone());
    let mut h = case.setup(
        "threads.spawn",
        t.spawn("case-notify", move || {
            let t = notifier.threads();
            if let Some(mut g) = t.lock_by(&theirs.0, notifier.clock().now() + SOON) {
                *g = true;
                t.condvar_notify_one(&theirs.1);
            }
        }),
    )?;
    let deadline = case.after(SOON);
    let mut g = t.lock_by(&shared.0, deadline).ok_or_else(|| case.breach("threads.lock_by", "answered `None` for a free mutex"))?;
    while !*g {
        g = t
            .condvar_wait_by(&shared.1, g, deadline)
            .ok_or_else(|| case.breach("threads.condvar_wait_by", "answered `None` though the notifier set the flag and notified"))?;
    }
    let held = t.lock(&shared.0).is_none();
    drop(g);
    let _ = t.join_by(&mut h, case.after(SOON));
    case.ensure(held, "threads.condvar_wait_by", || "answered a guard while the mutex was free".into())
}

/// How long past the waiter's deadline the notifier keeps the mutex.
const HOLD: Duration = Duration::from_secs(1);

/// Checks a notifier that keeps the mutex past the waiter's deadline: the wait answers `None` at
/// the deadline, without waiting for the mutex.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_condvar_retake_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_condvar_retake_deadline", w.clock()), w.threads());
    let shared = Arc::new((t.mutex(0_u32), t.condvar()));
    let released = Arc::new(AtomicBool::new(false));
    let g = t
        .lock_by(&shared.0, case.after(SOON))
        .ok_or_else(|| case.breach("threads.lock_by", "answered `None` for a free mutex"))?;
    let deadline = case.after(WAIT);
    let (theirs, notifier, flag) = (Arc::clone(&shared), w.clone(), Arc::clone(&released));
    let mut h = case.setup(
        "threads.spawn",
        t.spawn("case-keeper", move || {
            let t = notifier.threads();
            let clock = notifier.clock();
            if let Some(g) = t.lock_by(&theirs.0, clock.now() + SOON) {
                t.condvar_notify_one(&theirs.1);
                clock.sleep_by(deadline + HOLD);
                flag.store(true, Ordering::SeqCst);
                drop(g);
            }
        }),
    )?;
    let answer = t.condvar_wait_by(&shared.1, g, deadline).map(|g| *g);
    let (at, released_first) = (w.clock().now(), released.load(Ordering::SeqCst));
    let _ = t.join_by(&mut h, case.after(SOON));
    case.ensure(answer.is_none(), "threads.condvar_wait_by", || {
        format!("answered {answer:?} while the notifier held the mutex past the deadline")
    })?;
    case.ensure(at >= deadline, "threads.condvar_wait_by", || "answered `None` before its deadline".into())?;
    case.ensure(!released_first, "threads.condvar_wait_by", || {
        "answered only once the notifier unlocked: it waited for the mutex past its deadline".into()
    })
}

/// Checks a barrier: four threads, exactly one answers `Some(true)`; a thread alone answers
/// `None` at its deadline.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_barrier<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_barrier", w.clock()), w.threads());
    let b = Arc::new(t.barrier(FOUR));
    let deadline = case.after(SOON);
    let mut hs = Vec::new();
    for _ in 0..3 {
        let (theirs, b) = (w.clone(), Arc::clone(&b));
        hs.push(case.setup("threads.spawn", t.spawn("case-barrier", move || theirs.threads().barrier_wait_by(&b, deadline)))?);
    }
    let mut answers = Vec::from([t.barrier_wait_by(&b, deadline)]);
    for mut h in hs {
        answers.push(case.served("threads.join_by", t.join_by(&mut h, case.after(SOON)))?.ok().flatten().and_then(Result::ok).flatten());
    }
    let leaders = answers.iter().filter(|a| **a == Some(true)).count();
    case.ensure(leaders == 1 && answers.iter().all(Option::is_some), "threads.barrier_wait_by", || {
        format!("four arrivals answered {answers:?}, not one `Some(true)` and three `Some(false)`")
    })?;
    let alone = t.barrier(TWO);
    case.nothing_by("threads.barrier_wait_by", |by| t.barrier_wait_by(&alone, by))
}

/// Checks the barrier's width: `barrier(65_535)` is made, and `barrier(65_536)` panics.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_barrier_width<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_barrier_width", w.clock()), w.threads());
    let widest = catch_unwind(AssertUnwindSafe(|| drop(t.barrier(WIDEST))));
    case.ensure(widest.is_ok(), "threads.barrier", || "panicked for 65,535 threads".into())?;
    let wider = catch_unwind(AssertUnwindSafe(|| drop(t.barrier(WIDEST.saturating_add(1)))));
    case.ensure(wider.is_err(), "threads.barrier", || "made a barrier for 65,536 threads, past its 16-bit count".into())
}

/// Checks the world's atomics: four threads each add 1 10,000 times, and the total is exact.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_atomic_counts<W: World>(w: &W) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_atomic_counts", w.clock()), w.threads());
    let count = Arc::new(<AtomicOf<W, u64> as AtomicWord<u64>>::new(0));
    let mut hs = Vec::new();
    for _ in 0..4 {
        let c = Arc::clone(&count);
        hs.push(case.setup(
            "threads.spawn",
            t.spawn("case-count", move || {
                for _ in 0..10_000 {
                    c.fetch_add(1, Ordering::Relaxed);
                }
            }),
        )?);
    }
    for mut h in hs {
        let joined = case.served("threads.join_by", t.join_by(&mut h, case.after(SOON)))?;
        case.ensure(matches!(joined, Ok(Some(Ok(())))), "threads.join_by", || format!("a counting thread ended {joined:?}"))?;
    }
    let total = count.load(Ordering::SeqCst);
    case.ensure(total == 40_000, "AtomicWord::fetch_add", || format!("counted {total}, not 40,000"))
}

/// Checks a thread's handle in a forked child: `join` and `join_by` answer `Forked`, and
/// `unpark` returns.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's check fails.
pub fn threads_fork_guarded<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, t) = (Case::new("threads_fork_guarded", w.clock()), w.threads());
    let theirs = w.clone();
    let mut h = case.setup(
        "threads.spawn",
        t.spawn("case-forked", move || {
            theirs.threads().park_by(theirs.clock().now() + SOON);
        }),
    )?;
    let checked = in_child(case.name, forker, || {
        let joined = case.served("threads.join", t.join(&mut h))?.map(|j| j.map(drop));
        case.ensure(joined.as_ref().is_err_and(is_forked), "threads.join", || format!("answered {joined:?} in a forked child, not `Forked`"))?;
        let by = case.served("threads.join_by", t.join_by(&mut h, case.after(WAIT)))?.map(|j| j.map(drop));
        case.ensure(by.as_ref().is_err_and(is_forked), "threads.join_by", || format!("answered {by:?} in a forked child, not `Forked`"))?;
        t.unpark(&t.thread_of(&h));
        Ok(())
    });
    t.unpark(&t.thread_of(&h));
    let joined = case.served("threads.join_by", t.join_by(&mut h, case.after(SOON)))?;
    checked?;
    case.ensure(matches!(joined, Ok(Some(Ok(())))), "threads.join_by", || format!("answered {joined:?} in the parent after the fork"))
}
