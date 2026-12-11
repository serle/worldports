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

use std::{io, num::NonZeroUsize, thread};

use worldports::{NoOs, NoThreads, Scheduled, Threads, Timestamp, Word};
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
// waits through it; the stand-in `Os` never waits.
impl Scheduled<SimThreads> for ManualClock {}
impl Scheduled<SimThreads> for NoOs {}
