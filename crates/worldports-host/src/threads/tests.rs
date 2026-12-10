//! Unit tests of `LibcThreads`: spawn and join on the real kernel, and the locks, the barrier and
//! parking on std's threads, which Miri also runs.

use core::{num::NonZeroUsize, time::Duration};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    thread,
};

use worldports::{Clock, Threads, Timestamp};

use super::LibcThreads;
use crate::SystemClock;

/// The increments each of [`four_threads_count_under_the_lock`]'s threads makes: fewer under Miri,
/// which runs each step of the interpreter.
const COUNT: u64 = if cfg!(miri) { 40 } else { 10_000 };

/// A deadline `ms` milliseconds from now on the system clock.
fn in_ms(ms: u64) -> Timestamp {
    SystemClock.now() + Duration::from_millis(ms)
}

#[test]
#[cfg_attr(miri, ignore = "spawn and join: pidfds and thread names")]
fn a_spawned_thread_joins_once_with_its_value() {
    let t = LibcThreads;
    let mut h = t.spawn("spx-close", || 5912.25_f64).expect("a thread");
    let joined = t.join_by(&mut h, in_ms(5_000)).expect("no error").expect("in time");
    assert_eq!(joined.ok(), Some(5912.25));
    assert_eq!(t.join(&mut h).expect_err("spent").kind(), io::ErrorKind::InvalidInput);
}

#[test]
#[cfg_attr(miri, ignore = "spawn and join: pidfds and thread names")]
fn a_long_or_nul_name_is_refused() {
    let t = LibcThreads;
    assert_eq!(t.spawn("sixteen-bytes-xx", || ()).expect_err("too long").kind(), io::ErrorKind::InvalidInput);
    assert_eq!(t.spawn("spx\0", || ()).expect_err("a NUL").kind(), io::ErrorKind::InvalidInput);
    assert!(t.spawn("fifteen-bytes-x", || ()).is_ok());
}

#[test]
#[cfg_attr(miri, ignore = "spawn and join: pidfds and thread names")]
fn join_by_answers_none_at_its_deadline_and_the_handle_joins_later() {
    let t = LibcThreads;
    let mut h = t.spawn("spx-slow", move || thread::sleep(Duration::from_millis(200))).expect("a thread");
    assert!(t.join(&mut h).expect("a look").is_none());
    assert!(t.join_by(&mut h, in_ms(10)).expect("no error").is_none());
    assert!(t.join_by(&mut h, in_ms(5_000)).expect("no error").is_some());
}

#[test]
#[cfg_attr(miri, ignore = "spawn and join: pidfds and thread names")]
fn a_panicking_thread_answers_its_payload() {
    let t = LibcThreads;
    let mut h = t.spawn("spx-panics", || panic!("feed lost")).expect("a thread");
    let joined = t.join_by(&mut h, in_ms(5_000)).expect("no error").expect("in time");
    assert!(joined.is_err());
}

#[test]
fn a_held_lock_times_out_and_is_taken_after_the_unlock() {
    let t = LibcThreads;
    let m = Arc::new(t.mutex(0_u32));
    let g = t.lock(&m).expect("free");
    assert!(t.lock(&m).is_none());
    assert!(t.lock_by(&m, in_ms(20)).is_none());
    let theirs = Arc::clone(&m);
    let h = thread::spawn(move || *LibcThreads.lock_by(&theirs, in_ms(5_000)).expect("after the unlock") += 1);
    thread::sleep(Duration::from_millis(20));
    drop(g);
    h.join().expect("no panic");
    assert_eq!(*t.lock(&m).expect("free"), 1);
}

#[test]
fn four_threads_count_under_the_lock() {
    let t = LibcThreads;
    let m = Arc::new(t.mutex(0_u64));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let theirs = Arc::clone(&m);
            thread::spawn(move || {
                for _ in 0..COUNT {
                    *LibcThreads.lock_by(&theirs, in_ms(60_000)).expect("in time") += 1;
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("no panic");
    }
    assert_eq!(*t.lock(&m).expect("free"), 4 * COUNT);
}

#[test]
fn a_condvar_wait_sees_the_notify_and_times_out_without_one() {
    let t = LibcThreads;
    let shared = Arc::new((t.mutex(false), t.condvar()));
    let g = t.lock(&shared.0).expect("free");
    assert!(t.condvar_wait_by(&shared.1, g, in_ms(10)).is_none(), "no notify: the deadline");
    let theirs = Arc::clone(&shared);
    let h = thread::spawn(move || {
        *LibcThreads.lock_by(&theirs.0, in_ms(5_000)).expect("in time") = true;
        LibcThreads.condvar_notify_all(&theirs.1);
    });
    let deadline = in_ms(5_000);
    let mut g = t.lock_by(&shared.0, deadline).expect("in time");
    while !*g {
        g = t.condvar_wait_by(&shared.1, g, deadline).expect("notified in time");
    }
    drop(g);
    h.join().expect("no panic");
}

#[test]
fn a_barrier_releases_its_generation_with_one_leader() {
    let t = LibcThreads;
    let b = Arc::new(t.barrier(NonZeroUsize::new(3).expect("3")));
    let leaders = Arc::new(AtomicU32::new(0));
    let handles: Vec<_> = (0..3)
        .map(|_| {
            let (b, leaders) = (Arc::clone(&b), Arc::clone(&leaders));
            thread::spawn(move || {
                if LibcThreads.barrier_wait_by(&b, in_ms(5_000)).expect("released") {
                    leaders.fetch_add(1, Ordering::Relaxed);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("no panic");
    }
    assert_eq!(leaders.load(Ordering::Relaxed), 1);
    assert_eq!(t.barrier_wait_by(&t.barrier(NonZeroUsize::new(2).expect("2")), in_ms(10)), None, "alone: the deadline");
}

#[test]
#[should_panic(expected = "at most 65535")]
fn a_barrier_over_its_width_panics() {
    let _ = LibcThreads.barrier(NonZeroUsize::new(65_536).expect("not 0"));
}

#[test]
fn park_answers_an_unpark_and_times_out_without_one() {
    let t = LibcThreads;
    assert!(t.park_by(in_ms(10)).is_none());
    t.unpark(&t.current());
    assert!(t.park_by(in_ms(10)).is_some(), "the permit was given before the park");
    let me = t.current();
    let h = thread::spawn(move || LibcThreads.unpark(&me));
    assert!(t.park_by(in_ms(5_000)).is_some());
    h.join().expect("no panic");
}

#[test]
#[cfg_attr(miri, ignore = "spawn and join: pidfds and thread names")]
fn a_dropped_handle_detaches_its_thread() {
    let t = LibcThreads;
    let done = Arc::new(AtomicU32::new(0));
    let theirs = Arc::clone(&done);
    drop(t.spawn("spx-detached", move || theirs.store(1, Ordering::Release)).expect("a thread"));
    let deadline = in_ms(5_000);
    while done.load(Ordering::Acquire) == 0 {
        assert!(SystemClock.now() < deadline, "the detached thread ran");
        thread::yield_now();
    }
}

#[test]
fn the_locks_work_through_a_hosts_threads_part() {
    let t = crate::Host::<SystemClock>::default();
    let t = worldports::World::threads(&t);
    let m = t.mutex(1_u8);
    *t.lock(&m).expect("free") += 1;
    assert_eq!(*t.lock_by(&m, in_ms(1_000)).expect("free"), 2);
}
