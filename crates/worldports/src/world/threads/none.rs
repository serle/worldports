//! `NoThreads`: the stand-in for a world of one thread.

use core::{cell::Cell, convert::Infallible, fmt, marker::PhantomData, num::NonZeroUsize, sync::atomic};
use std::{
    io,
    sync::{Mutex, MutexGuard, TryLockError},
    thread,
};

use super::{Scheduled, Threads, Word};

use crate::{Leak, Timestamp, world::unsupported};

std::thread_local! {
    /// The one thread's park permit: an `unpark` of itself, taken by its next `park_by`.
    static PERMIT: Cell<bool> = const { Cell::new(false) };
}

/// The threads part of a world of one thread.
///
/// `spawn` answers `Unsupported`, and no other thread can wake a waiter, so `park_by` answers
/// `None` at once unless the thread unparked itself first (then `Some`, taking the permit), and
/// `condvar_wait_by` answers `None` at once. The locks work: a lock
/// with one thread can always be taken (unless that thread already holds it), so a program built
/// on a single-threaded world keeps its locking code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoThreads;

/// A thread [`NoThreads`] started: there is none.
pub struct NoJoinHandle<R>(Infallible, PhantomData<fn() -> R>);

impl<R> fmt::Debug for NoJoinHandle<R> {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {}
    }
}

impl<R> Leak for NoJoinHandle<R> {}

/// The one thread of a [`NoThreads`] world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoThread;

/// A mutex of [`NoThreads`]: taken without waiting, since no other thread can hold it.
pub struct NoMutex<T>(Mutex<T>);

impl<T> fmt::Debug for NoMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoMutex { .. }")
    }
}

/// A condition variable of [`NoThreads`]: no other thread can notify it.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCondvar;

/// A barrier of [`NoThreads`]: complete only for a count of one.
#[derive(Clone, Copy, Debug)]
pub struct NoBarrier(NonZeroUsize);

impl Threads for NoThreads {
    type JoinHandle<R: Send + 'static> = NoJoinHandle<R>;
    type Thread = NoThread;
    type Atomic<V: Word> = V::Std;
    type AtomicBool = atomic::AtomicBool;
    type AtomicPtr<T: 'static> = atomic::AtomicPtr<T>;
    type Mutex<T: Send> = NoMutex<T>;
    type MutexGuard<'a, T: Send + 'a> = MutexGuard<'a, T>;
    type Condvar = NoCondvar;
    type Barrier = NoBarrier;

    fn spawn<F, R>(&self, _name: &str, _f: F) -> io::Result<NoJoinHandle<R>>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        Err(unsupported())
    }

    fn thread_of<R: Send + 'static>(&self, h: &NoJoinHandle<R>) -> NoThread {
        match h.0 {}
    }

    fn current(&self) -> NoThread {
        NoThread
    }

    fn join<R: Send + 'static>(&self, h: &mut NoJoinHandle<R>) -> io::Result<Option<thread::Result<R>>> {
        match h.0 {}
    }

    fn join_by<R: Send + 'static>(&self, h: &mut NoJoinHandle<R>, _deadline: Timestamp) -> io::Result<Option<thread::Result<R>>> {
        match h.0 {}
    }

    fn park_by(&self, _deadline: Timestamp) -> Option<()> {
        PERMIT.replace(false).then_some(())
    }

    fn unpark(&self, _t: &NoThread) {
        PERMIT.set(true);
    }

    fn yield_now(&self) {}

    #[inline(always)]
    fn idle_hint(&self) {}

    fn spin_hint(&self) {
        core::hint::spin_loop();
    }

    fn mutex<T: Send>(&self, value: T) -> NoMutex<T> {
        NoMutex(Mutex::new(value))
    }

    fn lock<'a, T: Send + 'a>(&self, m: &'a NoMutex<T>) -> Option<MutexGuard<'a, T>> {
        match m.0.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    fn lock_by<'a, T: Send + 'a>(&self, m: &'a NoMutex<T>, _deadline: Timestamp) -> Option<MutexGuard<'a, T>> {
        self.lock(m)
    }

    fn condvar(&self) -> NoCondvar {
        NoCondvar
    }

    fn condvar_wait_by<'a, T: Send + 'a>(&self, _cv: &NoCondvar, guard: MutexGuard<'a, T>, _deadline: Timestamp) -> Option<MutexGuard<'a, T>> {
        drop(guard);
        None
    }

    fn condvar_notify_one(&self, _cv: &NoCondvar) {}

    fn condvar_notify_all(&self, _cv: &NoCondvar) {}

    fn barrier(&self, n: NonZeroUsize) -> NoBarrier {
        assert!(n.get() <= 65_535, "a barrier counts at most 65,535 threads, not {n}");
        NoBarrier(n)
    }

    fn barrier_wait_by(&self, b: &NoBarrier, _deadline: Timestamp) -> Option<bool> {
        (b.0.get() == 1).then_some(true)
    }
}

impl Scheduled<NoThreads> for NoThreads {}

#[cfg(test)]
mod tests {
    use core::num::NonZeroUsize;

    use super::NoThreads;
    use crate::{Threads, Timestamp};

    /// One thread: its locks work, a second take of a held lock is refused, and nothing wakes a
    /// waiter.
    #[test]
    fn one_thread_locks_and_never_waits() {
        let t = NoThreads;
        let m = t.mutex(6050_u32);
        let g = t.lock_by(&m, Timestamp::ZERO).expect("free");
        assert!(t.lock(&m).is_none());
        assert!(t.condvar_wait_by(&t.condvar(), g, Timestamp::ZERO).is_none());
        assert_eq!(*t.lock(&m).expect("free again"), 6050);
        assert!(t.park_by(Timestamp::ZERO).is_none());
        assert!(t.spawn("spx", || ()).is_err());
        assert_eq!(t.barrier_wait_by(&t.barrier(NonZeroUsize::MIN), Timestamp::ZERO), Some(true));
        assert_eq!(t.barrier_wait_by(&t.barrier(NonZeroUsize::new(2).expect("2")), Timestamp::ZERO), None);
    }
}
