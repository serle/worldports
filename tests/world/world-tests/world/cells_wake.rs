//! A cached cell wakes only when a thread waits for it: an initialisation, a panicking one and
//! an install that no thread waits for make no `os.futex_wake`, and one a `cached_by` sleeps on
//! makes the wake that ends the sleep.
//!
//! Doors: `World::cached`, `World::cached_by`, `World::install`, on the reference parts over a
//! kernel that lists the calls it is told of.

use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::Duration,
};

use worldports::{Reach, WorldCell, prelude::*};
use worldports_host::{Kernel, RawCall, SiteObserver, TypedCall, parts};

/// The real system, listing the entry of every call it is told of.
#[derive(Clone, Default)]
struct Listing(Arc<Mutex<Vec<&'static str>>>);

impl Listing {
    /// How many times `entry` was told since the last count, forgetting them.
    fn take(&self, entry: &str) -> usize {
        let mut told = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let n = told.iter().filter(|e| **e == entry).count();
        told.clear();
        n
    }
}

impl SiteObserver for Listing {}

// SAFETY: every call is `Linux`'s; this kernel only lists the calls it is told of.
unsafe impl Kernel for Listing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(call.entry());
        Ok(())
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn an_initialisation_no_thread_waits_for_tells_no_wake() {
    static LEVEL: WorldCell<u32> = WorldCell::new();
    static BROKEN: WorldCell<u32> = WorldCell::new();
    static INSTALLED: WorldCell<u32> = WorldCell::new();
    let kernel = Listing::default();
    let w = parts! { kernel: kernel.clone() };

    assert_eq!(w.cached(&LEVEL, || 6050), Some(&6050));
    assert_eq!(kernel.take("os.futex_wake"), 0, "the end of an initialisation with no waiter");
    assert_eq!(w.cached(&LEVEL, || 1), Some(&6050));
    assert_eq!(kernel.take("os.futex_wake"), 0, "a look that finds the value");

    let panicked = catch_unwind(AssertUnwindSafe(|| w.cached(&BROKEN, || panic!("no SPX quote"))));
    assert!(panicked.is_err());
    assert_eq!(kernel.take("os.futex_wake"), 0, "an initialisation that panics with no waiter");
    assert_eq!(w.cached(&BROKEN, || 7), Some(&7), "the cell is empty again, and the next look runs init");

    assert_eq!(*w.install(&INSTALLED, 9), 9);
    assert_eq!(kernel.take("os.futex_wake"), 0, "an install with no waiter");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_thread_that_waits_for_an_initialisation_is_woken_by_its_end() {
    static LEVEL: WorldCell<u32> = WorldCell::new();
    let kernel = Listing::default();
    let w = parts! { kernel: kernel.clone() };
    let (began, in_init) = mpsc::channel();
    let (finish, may_end) = mpsc::channel::<()>();
    thread::scope(|scope| {
        let w = &w;
        let initialiser = scope.spawn(move || {
            w.cached(&LEVEL, || {
                began.send(()).expect("the test waits");
                may_end.recv().expect("the test lets init end");
                6050
            })
            .copied()
        });
        in_init.recv().expect("init began");
        // An hour: only the wake at the end of init ends this wait.
        let waiter = scope.spawn(|| w.cached_by(&LEVEL, w.clock().now() + Duration::from_secs(3600), || 1).copied());
        // The waiter is asleep once it has told its wait; the wait itself comes after.
        while kernel.0.lock().unwrap_or_else(PoisonError::into_inner).iter().all(|e| *e != "os.futex_wait_by") {
            thread::yield_now();
        }
        thread::sleep(Duration::from_millis(20));
        assert_eq!(kernel.take("os.futex_wake"), 0, "no wake while init runs");
        finish.send(()).expect("init is waiting");
        assert_eq!(initialiser.join().expect("the initialiser"), Some(6050));
        assert_eq!(waiter.join().expect("the waiter"), Some(6050), "the sleeper was woken, an hour early");
    });
    assert_eq!(kernel.take("os.futex_wake"), 1, "one wake, for the one move of the word");
}
