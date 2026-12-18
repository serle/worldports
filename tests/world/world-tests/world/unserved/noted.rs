//! The reference threads part, noting each of its methods a case calls: the methods no kernel
//! is told of (`threads.mutex`, `threads.current`) are seen only here. The audited environment
//! keeps its notes the same way.

use std::{
    collections::BTreeSet,
    io,
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use worldports::{Clock, Env, Scheduled, Threads, Timestamp};
use worldports_host::{DlLoader, Kernel, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, LibcThreads, PosixShm, StdEnv, StdFs, SystemClock};

/// The methods of one part called so far, by entry name, shared by every clone.
#[derive(Clone, Default)]
pub(crate) struct Notes(Arc<Mutex<BTreeSet<&'static str>>>);

impl Notes {
    pub(crate) fn note(&self, entry: &'static str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(entry);
    }

    /// Returns the entries noted.
    pub(crate) fn noted(&self) -> BTreeSet<&'static str> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// `T`, with each call noted before it is made. Every type is `T`'s own.
#[derive(Clone)]
pub(crate) struct NotedThreads<T>(pub(crate) T, pub(crate) Notes);

impl<T: Threads> Threads for NotedThreads<T> {
    type JoinHandle<R: Send + 'static> = T::JoinHandle<R>;
    type Thread = T::Thread;
    type Atomic<V: worldports::Word> = T::Atomic<V>;
    type AtomicBool = T::AtomicBool;
    type AtomicPtr<P: 'static> = T::AtomicPtr<P>;
    type Mutex<V: Send> = T::Mutex<V>;
    type MutexGuard<'a, V: Send + 'a> = T::MutexGuard<'a, V>;
    type Condvar = T::Condvar;
    type Barrier = T::Barrier;

    #[track_caller]
    fn spawn<F, R>(&self, name: &str, f: F) -> io::Result<Self::JoinHandle<R>>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        self.1.note("threads.spawn");
        self.0.spawn(name, f)
    }
    fn thread_of<R: Send + 'static>(&self, h: &Self::JoinHandle<R>) -> Self::Thread {
        self.1.note("threads.thread_of");
        self.0.thread_of(h)
    }
    fn current(&self) -> Self::Thread {
        self.1.note("threads.current");
        self.0.current()
    }
    #[track_caller]
    fn join<R: Send + 'static>(&self, h: &mut Self::JoinHandle<R>) -> io::Result<Option<thread::Result<R>>> {
        self.1.note("threads.join");
        self.0.join(h)
    }
    #[track_caller]
    fn join_by<R: Send + 'static>(&self, h: &mut Self::JoinHandle<R>, deadline: Timestamp) -> io::Result<Option<thread::Result<R>>> {
        self.1.note("threads.join_by");
        self.0.join_by(h, deadline)
    }
    #[track_caller]
    fn park_by(&self, deadline: Timestamp) -> Option<()> {
        self.1.note("threads.park_by");
        self.0.park_by(deadline)
    }
    #[track_caller]
    fn unpark(&self, t: &Self::Thread) {
        self.1.note("threads.unpark");
        self.0.unpark(t);
    }
    #[track_caller]
    fn yield_now(&self) {
        self.1.note("threads.yield_now");
        self.0.yield_now();
    }
    fn spin_hint(&self) {
        self.1.note("threads.spin_hint");
        self.0.spin_hint();
    }
    fn idle_hint(&self) {
        self.1.note("threads.idle_hint");
        self.0.idle_hint();
    }
    fn mutex<V: Send>(&self, value: V) -> Self::Mutex<V> {
        self.1.note("threads.mutex");
        self.0.mutex(value)
    }
    #[track_caller]
    fn lock<'a, V: Send + 'a>(&self, m: &'a Self::Mutex<V>) -> Option<Self::MutexGuard<'a, V>> {
        self.1.note("threads.lock");
        self.0.lock(m)
    }
    #[track_caller]
    fn lock_by<'a, V: Send + 'a>(&self, m: &'a Self::Mutex<V>, deadline: Timestamp) -> Option<Self::MutexGuard<'a, V>> {
        self.1.note("threads.lock_by");
        self.0.lock_by(m, deadline)
    }
    fn condvar(&self) -> Self::Condvar {
        self.1.note("threads.condvar");
        self.0.condvar()
    }
    #[track_caller]
    fn condvar_wait_by<'a, V: Send + 'a>(&self, cv: &Self::Condvar, guard: Self::MutexGuard<'a, V>, deadline: Timestamp) -> Option<Self::MutexGuard<'a, V>> {
        self.1.note("threads.condvar_wait_by");
        self.0.condvar_wait_by(cv, guard, deadline)
    }
    #[track_caller]
    fn condvar_notify_one(&self, cv: &Self::Condvar) {
        self.1.note("threads.condvar_notify_one");
        self.0.condvar_notify_one(cv);
    }
    #[track_caller]
    fn condvar_notify_all(&self, cv: &Self::Condvar) {
        self.1.note("threads.condvar_notify_all");
        self.0.condvar_notify_all(cv);
    }
    fn barrier(&self, n: NonZeroUsize) -> Self::Barrier {
        self.1.note("threads.barrier");
        self.0.barrier(n)
    }
    #[track_caller]
    fn barrier_wait_by(&self, b: &Self::Barrier, deadline: Timestamp) -> Option<bool> {
        self.1.note("threads.barrier_wait_by");
        self.0.barrier_wait_by(b, deadline)
    }
}

/// Each reference part is scheduled by the noted threads as it is by the threads inside.
macro_rules! scheduled_by_noted_threads {
    ($( [$($g:tt)*] $part:ty ),* $(,)?) => {$(
        impl<$($g)* C2: Clock, K2: Kernel> Scheduled<NotedThreads<LibcThreads<C2, K2>>> for $part {}
    )*};
}

scheduled_by_noted_threads! {
    [] SystemClock,
    [K: Kernel,] StdFs<K>,
    [K: Kernel,] StdEnv<K>,
    [K: Kernel,] DlLoader<K>,
    [C: Clock, K: Kernel,] LibcOs<C, K>,
    [C: Clock, K: Kernel,] LibcNet<C, K>,
    [C: Clock, K: Kernel, E: Env + 'static,] LibcProcesses<C, K, E>,
    [C: Clock, K: Kernel,] LibcSignals<C, K>,
    [K: Kernel,] PosixShm<K>,
    [K: Kernel,] LibcRandom<K>,
    [C: Clock, K: Kernel,] NotedThreads<LibcThreads<C, K>>,
}
