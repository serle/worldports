//! Unit tests of the last look in `LibcThreads`' `_by` waits on the real kernel: what each waits
//! for lands, with no wake, while the waiter sleeps in `futex(2)`, so the wait can only time out
//! and the answer is what the look after the timeout finds.

use core::{num::NonZeroUsize, sync::atomic::AtomicU32, time::Duration};
use std::{
    format, fs,
    sync::{Arc, atomic::Ordering, mpsc},
    thread,
};

use worldports::{Clock, Threads, Timestamp};

use super::{LibcThread, LibcThreads, word};
use crate::{Kernel, Linux, SystemClock};

/// How far off each waiter's deadline is: time enough for it to reach its futex sleep first.
const WAIT_MS: u64 = 500;

/// A deadline [`WAIT_MS`] from now on the system clock.
fn deadline() -> Timestamp {
    SystemClock.now() + Duration::from_millis(WAIT_MS)
}

/// Starts `wait` on a new thread: the thread's id and the thread, to find its futex sleep by.
fn start<'s, T: Send + 's>(s: &'s thread::Scope<'s, '_>, wait: impl FnOnce() -> T + Send + 's) -> (thread::ScopedJoinHandle<'s, T>, i32, LibcThread) {
    let (tell, told) = mpsc::channel();
    let waiter = s.spawn(move || {
        tell.send((Linux.gettid().as_raw(), LibcThreads.current())).expect("the test waits for the thread");
        wait()
    });
    let (tid, thread) = told.recv().expect("the waiter's id");
    (waiter, tid, thread)
}

/// Returns once `waiter`, thread `tid`, sleeps in `futex(2)` on `word`, as `/proc` shows its
/// system call.
///
/// # Panics
///
/// When the waiter answers before it sleeps there: its deadline passed first.
fn until_asleep<T>(waiter: &thread::ScopedJoinHandle<'_, T>, tid: i32, word: &AtomicU32) {
    let path = format!("/proc/self/task/{tid}/syscall");
    let asleep = format!("{} {:#x} ", libc::SYS_futex, word.as_ptr().addr());
    while !fs::read_to_string(&path).is_ok_and(|now| now.starts_with(&asleep)) {
        assert!(!waiter.is_finished(), "the waiter answered before it slept on the word");
        thread::yield_now();
    }
}

/// Runs `wait` on a new thread and, once that thread sleeps in `futex(2)` on `word`, runs `land`,
/// which changes what the wait waits for without waking it: the futex then ends only at the
/// deadline, as if the wake had lost the race to the timeout.
fn land_while_asleep<T: Send>(word: &AtomicU32, wait: impl FnOnce() -> T + Send, land: impl FnOnce()) -> T {
    thread::scope(|s| {
        let (waiter, tid, _) = start(s, wait);
        until_asleep(&waiter, tid, word);
        land();
        waiter.join().expect("no panic")
    })
}

#[test]
#[cfg_attr(miri, ignore = "real threads, pidfds and /proc")]
fn join_by_answers_a_thread_that_ends_as_its_wait_times_out() {
    let t = LibcThreads;
    let mut h = t.spawn("spx-settle", || 5912.25_f64).expect("a thread");
    while !h.done() || t.task_alive(h.tid()).expect("a look") {
        thread::yield_now();
    }
    let inner = Arc::clone(&h.thread.0);
    inner.done.store(0, Ordering::Release);
    let joined = land_while_asleep(&inner.done, || t.join_by(&mut h, deadline()), || inner.done.store(1, Ordering::Release));
    let joined = joined.expect("no error").expect("the thread ended by the deadline");
    assert_eq!(joined.ok(), Some(5912.25));
}

#[test]
#[cfg_attr(miri, ignore = "real threads and /proc")]
fn lock_by_takes_a_lock_freed_as_its_wait_times_out() {
    let t = LibcThreads;
    let m = t.mutex(0_u32);
    let held = t.lock(&m).expect("free").into_word();
    let got = land_while_asleep(held, || t.lock_by(&m, deadline()).map(|mut g| *g += 1).is_some(), || held.store(word::FREE, Ordering::Release));
    assert!(got, "the lock was free by the deadline");
    assert_eq!(*t.lock(&m).expect("free again"), 1);
}

#[test]
#[cfg_attr(miri, ignore = "real threads and /proc")]
fn park_by_takes_a_permit_given_as_its_wait_times_out() {
    let t = LibcThreads;
    let permit = thread::scope(|s| {
        let (parked, tid, me) = start(s, || t.park_by(deadline()));
        until_asleep(&parked, tid, &me.0.permit);
        me.0.permit.store(1, Ordering::Release);
        parked.join().expect("no panic")
    });
    assert_eq!(permit, Some(()), "the permit was given by the deadline");
}

#[test]
#[cfg_attr(miri, ignore = "real threads and /proc")]
fn barrier_wait_by_is_released_as_its_wait_times_out() {
    let t = LibcThreads;
    let b = t.barrier(NonZeroUsize::new(2).expect("2"));
    let next_generation = word::BARRIER_MAX + 1;
    let released = land_while_asleep(&b.word, || t.barrier_wait_by(&b, deadline()), || b.word.store(next_generation, Ordering::Release));
    assert_eq!(released, Some(false), "the generation completed by the deadline");
}
