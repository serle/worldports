//! Unit tests of the join on the real kernel: a C destructor that outlasts the deadline, a signal
//! during the wait, the pidfd of a detached thread, the leak reports, a kernel out of
//! descriptors, and a forked child.

use core::{ffi::c_void, ptr, time::Duration};
use std::{
    format, fs, io,
    os::fd::OwnedFd,
    string::String,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Instant,
    vec::Vec,
};

use worldports::{Clock, Forked, Leak, Reach, Threads, Tid, Timestamp};

use super::{LibcJoinHandle, LibcThreads};
use crate::{Kernel, Leaked, Linux, RawCall, SiteObserver, SystemClock};

/// A deadline `ms` milliseconds from now on the system clock.
fn in_ms(ms: u64) -> Timestamp {
    SystemClock.now() + Duration::from_millis(ms)
}

/// A `pthread_key` destructor that runs 200 ms after the thread's Rust code is done.
unsafe extern "C" fn slow_destructor(_: *mut c_void) {
    thread::sleep(Duration::from_millis(200));
}

/// Starts a thread on `t` that answers 7, then runs [`slow_destructor`] as it exits.
fn with_slow_destructor<K: Kernel>(t: &LibcThreads<SystemClock, K>) -> LibcJoinHandle<u32, K> {
    t.spawn("spx-key", || {
        let mut key: libc::pthread_key_t = 0;
        // SAFETY: `key` is a live out-pointer; the destructor is an `extern "C" fn` of the right
        // type that touches nothing it is given.
        assert_eq!(unsafe { libc::pthread_key_create(&raw mut key, Some(slow_destructor)) }, 0);
        // SAFETY: `key` was just created; a non-null value makes the destructor run at exit.
        assert_eq!(unsafe { libc::pthread_setspecific(key, ptr::without_provenance(1)) }, 0);
        7
    })
    .expect("a thread")
}

#[test]
#[cfg_attr(miri, ignore = "real threads and pidfds")]
fn a_c_destructor_does_not_hold_join_by_past_its_deadline() {
    let t = LibcThreads;
    let mut h = with_slow_destructor(&t);
    thread::sleep(Duration::from_millis(20));
    let start = Instant::now();
    assert!(t.join_by(&mut h, in_ms(30)).expect("no error").is_none(), "the destructor still runs");
    assert!(start.elapsed() < Duration::from_millis(120), "{:?}", start.elapsed());
    let start = Instant::now();
    assert!(t.join(&mut h).expect("no error").is_none(), "a plain join looks");
    assert!(start.elapsed() < Duration::from_millis(20), "{:?}", start.elapsed());
    let joined = t.join_by(&mut h, in_ms(5_000)).expect("no error").expect("in time");
    assert_eq!(joined.ok(), Some(7));
}

extern "C" fn on_signal(_: libc::c_int) {}

#[test]
#[cfg_attr(miri, ignore = "real threads, pidfds and signals")]
fn a_signal_during_join_by_waits_on_to_the_same_deadline() {
    // SAFETY: an all-zero `sigaction` is a valid value of the C struct.
    let mut sa: libc::sigaction = unsafe { core::mem::zeroed() };
    sa.sa_sigaction = on_signal as *const () as usize;
    sa.sa_flags = libc::SA_RESTART;
    // SAFETY: `sa` is live for the call; its handler is an `extern "C" fn` that does nothing.
    assert_eq!(unsafe { libc::sigaction(libc::SIGUSR2, &raw const sa, ptr::null_mut()) }, 0);
    let t = LibcThreads;
    let mut h = with_slow_destructor(&t);
    // SAFETY: reads the calling thread's own id.
    let me = unsafe { libc::pthread_self() };
    let kicker = thread::spawn(move || {
        thread::sleep(Duration::from_millis(60));
        // SAFETY: `me` is the test's thread, which outlives this one (it joins it below).
        unsafe { libc::pthread_kill(me, libc::SIGUSR2) };
    });
    let joined = t.join_by(&mut h, in_ms(5_000)).expect("a signal is no error").expect("in time");
    assert_eq!(joined.ok(), Some(7));
    kicker.join().expect("no panic");
}

/// The descriptors open in this process.
fn open_descriptors() -> usize {
    fs::read_dir("/proc/self/fd").expect("/proc").count()
}

#[test]
#[cfg_attr(miri, ignore = "real threads and pidfds")]
fn detached_threads_leave_no_pidfd_open() {
    let before = open_descriptors();
    let running = Arc::new(AtomicU32::new(0));
    for _ in 0..500 {
        let r = Arc::clone(&running);
        r.fetch_add(1, Ordering::SeqCst);
        drop(
            LibcThreads
                .spawn("spx-short", move || {
                    r.fetch_sub(1, Ordering::SeqCst);
                })
                .expect("a thread"),
        );
    }
    let deadline = in_ms(10_000);
    while running.load(Ordering::SeqCst) != 0 {
        assert!(SystemClock.now() < deadline, "the threads ran");
        thread::yield_now();
    }
    thread::sleep(Duration::from_millis(200));
    let after = open_descriptors();
    assert!(after <= before + 2, "{before} descriptors before, {after} after");
}

/// A kernel that records each leak report, and can answer `EMFILE` to every thread pidfd.
#[derive(Clone, Default)]
struct Seeing {
    leaks: Arc<Mutex<Vec<String>>>,
    no_pidfds: bool,
}

impl SiteObserver for Seeing {}

// SAFETY: every call but `pidfd_open_thread` is `Linux`'s; that one is the real call, or a refusal
// that makes nothing.
unsafe impl Kernel for Seeing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn leak(&self, resource: Leaked<'_>) {
        self.leaks.lock().unwrap_or_else(PoisonError::into_inner).push(format!("{resource:?}"));
    }
    fn pidfd_open_thread(&self, tid: Tid) -> io::Result<OwnedFd> {
        if self.no_pidfds {
            return Err(io::Error::from_raw_os_error(libc::EMFILE));
        }
        Linux.pidfd_open_thread(tid)
    }
}

#[test]
#[cfg_attr(miri, ignore = "real threads and pidfds")]
fn a_kept_handle_and_a_dropped_running_one_are_reported() {
    let k = Seeing::default();
    let t = LibcThreads::with_kernel(SystemClock, k.clone());
    let release = Arc::new(AtomicU32::new(0));
    let theirs = Arc::clone(&release);
    let running = t
        .spawn("spx-running", move || {
            while theirs.load(Ordering::SeqCst) == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        })
        .expect("a thread");
    drop(running);
    t.spawn("spx-kept", || ()).expect("a thread").leak();
    release.store(1, Ordering::SeqCst);
    let leaks = k.leaks.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(leaks, [r#"Detached { name: "spx-running" }"#, r#"Thread { name: "spx-kept" }"#]);
}

#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn with_no_pidfd_a_plain_join_still_never_waits() {
    let t = LibcThreads::with_kernel(SystemClock, Seeing { no_pidfds: true, ..Seeing::default() });
    let mut h = with_slow_destructor(&t);
    thread::sleep(Duration::from_millis(20));
    let start = Instant::now();
    assert!(t.join(&mut h).expect("no error").is_none(), "the destructor still runs");
    assert!(start.elapsed() < Duration::from_millis(20), "{:?}", start.elapsed());
    let deadline = in_ms(5_000);
    let joined = loop {
        if let Some(j) = t.join(&mut h).expect("no error") {
            break j;
        }
        assert!(SystemClock.now() < deadline, "the thread ended");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(joined.ok(), Some(7));
}

#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_forked_child_cannot_join_its_parents_thread() {
    let t = LibcThreads;
    let mut h = t.spawn("spx-parent", || thread::sleep(Duration::from_millis(300))).expect("a thread");
    // SAFETY: the child calls only `join` (a check of the fork guard, which answers at once) and
    // `_exit`; it allocates and locks nothing another thread may have held.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        let code = match t.join(&mut h) {
            Err(e) if e.get_ref().is_some_and(|inner| inner.is::<Forked>()) => 0,
            _ => 1,
        };
        core::mem::forget(h);
        // SAFETY: ends the child without running the parent's exit handlers.
        unsafe { libc::_exit(code) };
    }
    let mut status = 0;
    // SAFETY: `pid` is this process's child; `status` is a live out-pointer.
    assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid);
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "the child's join answered `Forked`");
    t.join_by(&mut h, in_ms(5_000)).expect("no error").expect("in time").expect("no panic");
}
