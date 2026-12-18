//! `ScheduledOs`: the stand-in `Os` of a simulated world, whose waits block in the simulator's
//! scheduler.

use core::{
    num::NonZeroUsize,
    ptr,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};
use std::{
    fs::File,
    io::{PipeReader, PipeWriter},
    net::{TcpListener, TcpStream, UdpSocket},
    os::unix::net::{UnixDatagram, UnixListener, UnixStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    vec::Vec,
};

use super::{AsDescriptor, Clock, CpuFeatures, Descriptors, LibraryFd, Never, NoOs, Os, Pgid, Pid, Pthread, RingIssuer, Scheduler, Tid, WaitEnd, Watched, scheduler, set_scheduler};
use crate::{Timestamp, WallClockId, WallTime};

/// [`NoOs`] for a world whose threads take turns: its futex waits and its spins block in the
/// calling thread's [`Scheduler`], and every other call answers as `NoOs` does.
///
/// It spares a simulator that models no kernel from writing an `Os` of its own: a
/// [`cached_by`](crate::World::cached_by) that finds another thread running `init` waits in the
/// scheduler, and is woken by the cell's own wake. `C` is the world's clock, on which a deadline
/// is read. The parts of one world share one value (a clone is the same part), since a wake
/// reaches the waiters of the part it is made on.
///
/// The simulator opts in for its own threads, once it installs its scheduler on each of them:
///
/// ```ignore
/// impl Scheduled<SimThreads> for ScheduledOs<SimClock> {}
/// ```
///
/// # What it asks of the scheduler
///
/// A wait is one [`Scheduler::block`], whose `ready` becomes true by a wake, by a store to a
/// spun word, or by the clock reaching the deadline. So the scheduler evaluates it again each
/// time another thread has run, and after the clock has moved: a hand-moved clock calls
/// [`Scheduler::advanced`] for its own sleepers alone, so one moved from outside the scheduler's
/// threads is the scheduler's to notice. A futex wait ends by a
/// wake or its deadline and never by the store alone, so a program that stores and forgets to
/// wake is seen to hang.
///
/// # Panics
///
/// A wait that has to block panics on a thread with no scheduler
/// ([`set_scheduler`](crate::set_scheduler)): there is nothing for it to block in.
#[derive(Clone, Debug)]
pub struct ScheduledOs<C: Clock> {
    clock: C,
    waiters: Arc<Mutex<Vec<Waiter>>>,
}

/// One futex wait under way.
#[derive(Debug)]
struct Waiter {
    /// The address of the word it waits on.
    word: usize,
    woken: Arc<AtomicBool>,
}

/// A waiter's place in the list, left however its wait ends, an unwind included.
struct Place<'a, C: Clock> {
    os: &'a ScheduledOs<C>,
    woken: Arc<AtomicBool>,
}

impl<C: Clock> Drop for Place<'_, C> {
    fn drop(&mut self) {
        self.os.waiters().retain(|w| !Arc::ptr_eq(&w.woken, &self.woken));
    }
}

/// Puts a thread's scheduler back when dropped.
struct Hooked(Option<&'static dyn Scheduler>);

impl Drop for Hooked {
    fn drop(&mut self) {
        set_scheduler(self.0);
    }
}

impl<C: Clock> ScheduledOs<C> {
    /// Creates the part of a world whose clock is `clock`.
    #[must_use]
    pub fn new(clock: C) -> Self {
        Self { clock, waiters: Arc::default() }
    }

    fn waiters(&self) -> MutexGuard<'_, Vec<Waiter>> {
        self.waiters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns whether the clock has reached `deadline`, making no scheduling point: the
    /// scheduler itself asks, from inside a block.
    fn reached(&self, deadline: Timestamp) -> bool {
        let _hooked = Hooked(set_scheduler(None));
        self.clock.now() >= deadline
    }

    /// Blocks in the thread's scheduler until `ready` or `deadline`.
    #[track_caller]
    fn block(&self, deadline: Timestamp, ready: impl Fn() -> bool) {
        let Some(hook) = scheduler() else {
            panic!("a wait of `ScheduledOs` on a thread with no scheduler: the simulator installs one on each of its threads with `set_scheduler`");
        };
        hook.block(deadline, &|| ready() || self.reached(deadline));
    }

    /// Waits until `look` answers, or `deadline`: the last look is made after the wait.
    #[track_caller]
    fn spin<T>(&self, deadline: Timestamp, look: impl Fn() -> Option<T>) -> Option<T> {
        look().or_else(|| {
            self.block(deadline, || look().is_some());
            look()
        })
    }
}

impl<C: Clock> Descriptors for ScheduledOs<C> {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

/// A world over std's own types takes this part too, as it takes [`NoOs`].
macro_rules! std_descriptors {
    ($($res:ty),*) => {$(
        impl<C: Clock> AsDescriptor<ScheduledOs<C>> for $res {
            #[inline]
            fn as_descriptor(&self) {}
        }
    )*};
}

std_descriptors!(File, UnixStream, UnixListener, UnixDatagram, TcpStream, TcpListener, UdpSocket, PipeReader, PipeWriter);

impl<C: Clock> Os for ScheduledOs<C> {
    type Mapping = Never;
    type Fd = Never;
    type Pidfd = Never;
    type Poller = Never;
    type Ring<I: RingIssuer> = Never;
    type Completion<'r, I: RingIssuer> = Never;
    type ForkGuard = NoOs;

    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        NoOs.clock_gettime(clock)
    }
    fn getpid(&self) -> Pid {
        NoOs.getpid()
    }
    fn getppid(&self) -> Pid {
        NoOs.getppid()
    }
    fn gettid(&self) -> Tid {
        NoOs.gettid()
    }
    fn getpgrp(&self) -> Pgid {
        NoOs.getpgrp()
    }
    fn pthread_self(&self) -> Pthread {
        NoOs.pthread_self()
    }
    fn geteuid(&self) -> u32 {
        NoOs.geteuid()
    }
    fn getuid(&self) -> u32 {
        NoOs.getuid()
    }
    fn page_size(&self) -> NonZeroUsize {
        NoOs.page_size()
    }
    fn cpu_features(&self) -> CpuFeatures {
        NoOs.cpu_features()
    }

    #[track_caller]
    fn futex_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd> {
        let place = {
            // The word is read under the list's lock, as the kernel reads it under its bucket's: a
            // waker that stored and then found no waiter is seen here.
            let mut waiters = self.waiters();
            if word.load(Ordering::Acquire) != expected {
                return Some(WaitEnd::Changed);
            }
            let woken = Arc::new(AtomicBool::new(false));
            waiters.push(Waiter {
                word: ptr::from_ref(word).addr(),
                woken: Arc::clone(&woken),
            });
            drop(waiters);
            Place { os: self, woken }
        };
        self.block(deadline, || place.woken.load(Ordering::Acquire));
        place.woken.load(Ordering::Acquire).then_some(WaitEnd::Woken)
    }

    fn futex_wake(&self, word: &AtomicU32, n: u32) -> u32 {
        let at = ptr::from_ref(word).addr();
        let mut woken = 0;
        self.waiters().retain(|w| {
            let wakes = w.word == at && woken < n;
            if wakes {
                w.woken.store(true, Ordering::Release);
                woken += 1;
            }
            !wakes
        });
        if let Some(hook) = scheduler().filter(|_| !thread::panicking()) {
            hook.point();
        }
        woken
    }

    #[track_caller]
    fn spin_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<u32> {
        self.spin(deadline, || Some(word.load(Ordering::Acquire)).filter(|&v| v != expected))
    }

    #[track_caller]
    fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, deadline: Timestamp) -> Option<u64> {
        self.spin(deadline, || Some(word.load(Ordering::Acquire)).filter(|&v| v != expected))
    }

    /// Asks `done` again each time a watched word has changed, and once more at the deadline.
    #[track_caller]
    fn spin_until_by<T>(&self, watch: &[Watched<'_>], deadline: Timestamp, mut done: impl FnMut() -> Option<T>) -> Option<T> {
        loop {
            let seen: Vec<u64> = watch.iter().map(|w| w.load()).collect();
            if let Some(found) = done() {
                return Some(found);
            }
            if self.reached(deadline) {
                return done();
            }
            self.block(deadline, || watch.iter().zip(&seen).any(|(w, was)| w.load() != *was));
        }
    }

    fn fork_guard(&self) -> NoOs {
        NoOs
    }
}
