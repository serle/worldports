//! Name lookups at their deadline and under kernels that answer late or falsely: a lookup still
//! running at its deadline answers `Ok(None)`, one done before the wait or as it reaches the
//! deadline answers its result, and no answer of the resolver rows frees a lookup glibc still
//! holds.

use std::{
    io,
    net::SocketAddr,
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use worldports::{Clock, Reach, prelude::*};
use worldports_host::{Host, Kernel, Linux, NameLookup, RawCall, SiteObserver, SystemClock};

/// A kernel whose `getaddrinfo_a` answers `Ok` without starting the lookup: to glibc's status it
/// runs for good, the slowest lookup there is.
#[derive(Clone, Copy, Debug, Default)]
struct Unstarted;

impl SiteObserver for Unstarted {}

// SAFETY: every call but `getaddrinfo_a` is the real one; that one makes no call, and no answer
// of it is trusted.
unsafe impl Kernel for Unstarted {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn getaddrinfo_a(&self, _: &NameLookup) -> io::Result<()> {
        Ok(())
    }
}

/// A kernel whose `gai_suspend` is reached 50 ms late, as a preempted caller's is: the lookup has
/// ended before the wait begins.
#[derive(Clone, Copy, Debug, Default)]
struct LateSuspend;

impl SiteObserver for LateSuspend {}

// SAFETY: every call is the real one; `gai_suspend` only sleeps first.
unsafe impl Kernel for LateSuspend {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn gai_suspend(&self, lookup: &NameLookup, timeout: Duration) -> io::Result<()> {
        thread::sleep(Duration::from_millis(50));
        Linux.gai_suspend(lookup, timeout)
    }
}

/// A kernel whose lookup starts in the wait and ends as the wait reaches its deadline:
/// `getaddrinfo_a` answers `Ok` without starting it, and `gai_suspend` starts it, waits for it
/// to end, then sleeps past the time it was given.
#[derive(Clone, Copy, Debug, Default)]
struct EndsAtTheDeadline;

impl SiteObserver for EndsAtTheDeadline {}

// SAFETY: every call but `getaddrinfo_a` and `gai_suspend` is the real one; `getaddrinfo_a` makes
// no call, and no answer of it is trusted. `gai_suspend` starts the lookup with the real `getaddrinfo_a`, once, since
// the caller's wait ends past its deadline.
unsafe impl Kernel for EndsAtTheDeadline {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn getaddrinfo_a(&self, _: &NameLookup) -> io::Result<()> {
        Ok(())
    }
    fn gai_suspend(&self, lookup: &NameLookup, timeout: Duration) -> io::Result<()> {
        Linux.getaddrinfo_a(lookup)?;
        Linux.gai_suspend(lookup, Duration::from_secs(5))?;
        thread::sleep(timeout + Duration::from_millis(20));
        Ok(())
    }
}

/// A kernel that starts the lookup and then answers `EAGAIN`, as a fault after the effect does.
#[derive(Clone, Copy, Debug, Default)]
struct FaultAfterStart;

impl SiteObserver for FaultAfterStart {}

// SAFETY: every call is the real one; `getaddrinfo_a`'s answer is replaced, and no answer of it
// is trusted.
unsafe impl Kernel for FaultAfterStart {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn getaddrinfo_a(&self, lookup: &NameLookup) -> io::Result<()> {
        Linux.getaddrinfo_a(lookup)?;
        Err(io::Error::from_raw_os_error(libc::EAGAIN))
    }
}

/// The lookups a [`CountingCancel`] kernel's `gai_cancel` cancelled.
static CANCELLED: AtomicU32 = AtomicU32::new(0);

/// The real kernel, counting the lookups `gai_cancel` cancelled.
#[derive(Clone, Copy, Debug, Default)]
struct CountingCancel;

impl SiteObserver for CountingCancel {}

// SAFETY: every call is the real one, its answer passed on unchanged.
unsafe impl Kernel for CountingCancel {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn gai_cancel(&self, lookup: &NameLookup) -> io::Result<bool> {
        let cancelled = Linux.gai_cancel(lookup)?;
        CANCELLED.fetch_add(u32::from(cancelled), Ordering::Relaxed);
        Ok(cancelled)
    }
}

/// Lookups abandoned at their deadline are all freed: those glibc cancelled at once (their status
/// stays running), the rest once they end.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn abandoned_lookups_are_all_freed() {
    let w = Host::with_kernel(CountingCancel);
    // glibc's resolver threads, once made, idle a while: a lookup handed to an idle one is
    // queued, and so cancellable, until the thread takes it.
    for _ in 0..4 {
        w.net().resolve_by("localhost", 5912, SystemClock.now() + Duration::from_secs(5)).expect("a lookup");
    }
    for _ in 0..200 {
        w.net().resolve_by("localhost", 5912, SystemClock.now()).expect("no error");
    }
    assert!(CANCELLED.load(Ordering::Relaxed) > 0, "some lookup was queued when cancelled");
    let started = Instant::now();
    while w.net().stats().resolve_leaks != 0 {
        assert!(started.elapsed() < Duration::from_secs(2), "an abandoned lookup was never freed");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A lookup started and dropped is freed at once when glibc cancelled it and once it ends
/// otherwise; one that has ended answers the same at each call.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn a_lookup_started_answers_once_ended_and_is_freed_by_its_drop() {
    let net = Host.net();
    let lookup = net.resolve_start("127.0.0.1", 5912).expect("a lookup");
    let started = Instant::now();
    let answer = loop {
        assert!(started.elapsed() < Duration::from_secs(5), "the lookup never ended");
        match net.resolve(&lookup).expect("an answer") {
            Some(addrs) => break addrs,
            None => thread::sleep(Duration::from_millis(1)),
        }
    };
    assert_eq!(answer, ["127.0.0.1:5912".parse::<SocketAddr>().expect("an address")]);
    assert_eq!(net.resolve(&lookup).expect("the same answer"), Some(answer));
    drop(lookup);
    for _ in 0..200 {
        drop(net.resolve_start("localhost", 5912).expect("a lookup"));
    }
    while net.stats().resolve_leaks != 0 {
        assert!(started.elapsed() < Duration::from_secs(5), "a dropped lookup was never freed");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A lookup still running at a deadline of 1, 5 or 30 ms answers `Ok(None)` at that deadline,
/// and stays held, counted, since glibc never reports it ended.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn a_lookup_running_at_its_deadline_answers_none() {
    let w = Host::with_kernel(Unstarted);
    let held = w.net().stats().resolve_leaks;
    for ms in [1, 5, 30] {
        let wait = Duration::from_millis(ms);
        let started = Instant::now();
        let answer = w.net().resolve_by("spx.example", 443, SystemClock.now() + wait).map_err(|e| e.to_string());
        let took = started.elapsed();
        assert_eq!(answer, Ok(None), "{ms} ms");
        assert!(took >= wait && took < wait + Duration::from_millis(500), "{ms} ms took {took:?}");
    }
    assert_eq!(w.net().stats().resolve_leaks, held + 3, "a lookup glibc never ended is never freed");
}

/// A lookup that ended before the wait began answers its result.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn a_lookup_done_before_the_wait_answers_its_result() {
    let w = Host::with_kernel(LateSuspend);
    let answer = w.net().resolve_by("127.0.0.1", 5912, SystemClock.now() + Duration::from_secs(5)).map_err(|e| e.to_string());
    let port: SocketAddr = "127.0.0.1:5912".parse().expect("an address");
    assert_eq!(answer, Ok(Some(vec![port])));
}

/// A lookup that ends as the wait reaches its deadline answers its result: the wait is followed
/// by one last look at the lookup's status.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn a_lookup_that_ends_at_the_deadline_answers_its_result() {
    let w = Host::with_kernel(EndsAtTheDeadline);
    let answer = w.net().resolve_by("127.0.0.1", 5912, SystemClock.now() + Duration::from_millis(50)).map_err(|e| e.to_string());
    let port: SocketAddr = "127.0.0.1:5912".parse().expect("an address");
    assert_eq!(answer, Ok(Some(vec![port])));
}

/// A start that answers `Err` after starting the lookup answers that error, and the lookup is
/// freed once glibc ends it, never while it runs.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn a_fault_after_the_start_frees_the_lookup_once_it_ends() {
    let w = Host::with_kernel(FaultAfterStart);
    let e = w.net().resolve_by("127.0.0.1", 5912, SystemClock.now() + Duration::from_secs(5)).expect_err("the fault");
    assert_eq!(e.raw_os_error(), Some(libc::EAGAIN));
    let started = Instant::now();
    while w.net().stats().resolve_leaks != 0 {
        assert!(started.elapsed() < Duration::from_secs(2), "the ended lookup was never freed");
        thread::sleep(Duration::from_millis(1));
    }
}
