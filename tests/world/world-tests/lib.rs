//! The world tier's test package; its one test binary is `world`. The contract's README and the
//! repository's are doc-tested here, where the implementation their examples run on is a
//! dependency: the contract itself depends on none. It also holds the stand-ins the compile-fail
//! cases import.

/// The contract's README, whose examples run on `worldports_host::Host`.
#[cfg(doctest)]
#[doc = include_str!("../../../crates/worldports/README.md")]
pub struct ContractReadme;

/// The repository's README, whose example runs on `worldports_host::Host` and under `parts!`.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
pub struct RepositoryReadme;

/// The guide's chapter `00-overview.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/00-overview.md")]
pub struct GuideOverview;

/// The guide's chapter `01-worlds.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/01-worlds.md")]
pub struct GuideWorlds;

/// The guide's chapter `02-waiting.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/02-waiting.md")]
pub struct GuideWaiting;

/// The guide's chapter `03-time.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/03-time.md")]
pub struct GuideTime;

/// The guide's chapter `04-files.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/04-files.md")]
pub struct GuideFiles;

/// The guide's chapter `05-net.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/05-net.md")]
pub struct GuideNet;

/// The guide's chapter `06-ring.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/06-ring.md")]
pub struct GuideRing;

/// The guide's chapter `07-processes-signals.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/07-processes-signals.md")]
pub struct GuideProcessesSignals;

/// The guide's chapter `08-heterogeneous.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/08-heterogeneous.md")]
pub struct GuideHeterogeneous;

/// The guide's chapter `09-memory-random.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/09-memory-random.md")]
pub struct GuideMemoryRandom;

/// The guide's chapter `10-other-parts.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/10-other-parts.md")]
pub struct GuideOtherParts;

/// The guide's chapter `11-calls.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/11-calls.md")]
pub struct GuideCalls;

/// The guide's chapter `12-staying-in-the-world.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/12-staying-in-the-world.md")]
pub struct GuideStayingInTheWorld;

/// The guide's chapter `13-threads.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/13-threads.md")]
pub struct GuideThreads;

/// The guide's chapter `14-cells.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/14-cells.md")]
pub struct GuideCells;

/// The guide's chapter `15-simulation.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/15-simulation.md")]
pub struct GuideSimulation;

/// The guide's chapter `16-fork.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/16-fork.md")]
pub struct GuideFork;

/// The guide's chapter `17-conformance.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/17-conformance.md")]
pub struct GuideConformance;

/// The guide's chapter `18-codebase.md`, whose examples are compiled here.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/18-codebase.md")]
pub struct GuideCodebase;

use std::{io, num::NonZeroUsize, thread};

use worldports::{NoOs, NoThreads, Scheduled, ScheduledOs, Threads, Timestamp, Word};
use worldports_host::ManualClock;

/// A simulated `Threads` as the compile-fail cases need one: a type of its own, scheduling only
/// the parts it opts in, as a simulator's does. Its calls are the single-threaded stand-in's.
#[derive(Clone, Copy, Debug)]
pub struct SimThreads;

impl Threads for SimThreads {
    type JoinHandle<R: Send + 'static> = <NoThreads as Threads>::JoinHandle<R>;
    type Thread = <NoThreads as Threads>::Thread;
    type Atomic<V: Word> = <NoThreads as Threads>::Atomic<V>;
    type AtomicBool = <NoThreads as Threads>::AtomicBool;
    type AtomicPtr<T: 'static> = <NoThreads as Threads>::AtomicPtr<T>;
    type Mutex<T: Send> = <NoThreads as Threads>::Mutex<T>;
    type MutexGuard<'a, T: Send + 'a> = <NoThreads as Threads>::MutexGuard<'a, T>;
    type Condvar = <NoThreads as Threads>::Condvar;
    type Barrier = <NoThreads as Threads>::Barrier;

    fn spawn<F, R>(&self, name: &str, f: F) -> io::Result<Self::JoinHandle<R>>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        NoThreads.spawn(name, f)
    }
    fn thread_of<R: Send + 'static>(&self, h: &Self::JoinHandle<R>) -> Self::Thread {
        NoThreads.thread_of(h)
    }
    fn current(&self) -> Self::Thread {
        NoThreads.current()
    }
    fn join<R: Send + 'static>(&self, h: &mut Self::JoinHandle<R>) -> io::Result<Option<thread::Result<R>>> {
        NoThreads.join(h)
    }
    fn join_by<R: Send + 'static>(&self, h: &mut Self::JoinHandle<R>, deadline: Timestamp) -> io::Result<Option<thread::Result<R>>> {
        NoThreads.join_by(h, deadline)
    }
    fn park_by(&self, deadline: Timestamp) -> Option<()> {
        NoThreads.park_by(deadline)
    }
    fn unpark(&self, t: &Self::Thread) {
        NoThreads.unpark(t);
    }
    fn yield_now(&self) {}
    fn spin_hint(&self) {
        NoThreads.spin_hint();
    }
    fn idle_hint(&self) {
        self.spin_hint();
    }
    fn mutex<T: Send>(&self, value: T) -> Self::Mutex<T> {
        NoThreads.mutex(value)
    }
    fn lock<'a, T: Send + 'a>(&self, m: &'a Self::Mutex<T>) -> Option<Self::MutexGuard<'a, T>> {
        NoThreads.lock(m)
    }
    fn lock_by<'a, T: Send + 'a>(&self, m: &'a Self::Mutex<T>, deadline: Timestamp) -> Option<Self::MutexGuard<'a, T>> {
        NoThreads.lock_by(m, deadline)
    }
    fn condvar(&self) -> Self::Condvar {
        NoThreads.condvar()
    }
    fn condvar_wait_by<'a, T: Send + 'a>(&self, cv: &Self::Condvar, guard: Self::MutexGuard<'a, T>, deadline: Timestamp) -> Option<Self::MutexGuard<'a, T>> {
        NoThreads.condvar_wait_by(cv, guard, deadline)
    }
    fn condvar_notify_one(&self, cv: &Self::Condvar) {
        NoThreads.condvar_notify_one(cv);
    }
    fn condvar_notify_all(&self, cv: &Self::Condvar) {
        NoThreads.condvar_notify_all(cv);
    }
    fn barrier(&self, n: NonZeroUsize) -> Self::Barrier {
        NoThreads.barrier(n)
    }
    fn barrier_wait_by(&self, b: &Self::Barrier, deadline: Timestamp) -> Option<bool> {
        NoThreads.barrier_wait_by(b, deadline)
    }
}

impl Scheduled<Self> for SimThreads {}
// The simulator's opt-ins: once it installs the scheduler hook on every thread, a `ManualClock`
// waits through it.
impl Scheduled<SimThreads> for ManualClock {}
// `NoOs` answers a futex wait at once from the word, which is right only where no other thread
// can store it. It is right here: `SimThreads` runs the single-threaded stand-in's calls, so no
// second thread ever exists to store the word. A simulator whose threads take turns gives its
// world `ScheduledOs`, or an `Os` of its own whose waits block in its scheduler.
impl Scheduled<SimThreads> for NoOs {}
impl Scheduled<SimThreads> for ScheduledOs<ManualClock> {}
