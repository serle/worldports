//! `LibcThreads`' locks: `LibcMutex` and its guard, `LibcCondvar`, `LibcBarrier`, each a 32-bit
//! futex word, and `Until`, the kernel futex with a call's deadline.

use core::{
    cell::UnsafeCell,
    fmt,
    marker::PhantomData,
    mem,
    ops::{Deref, DerefMut},
    sync::atomic::AtomicU32,
};

use super::word::{self, Futex};
use crate::{Kernel, LibcOs, linux::os as raw};
use worldports::{Clock, Timestamp};

/// A mutex of [`LibcThreads`](struct@super::LibcThreads): a three-state futex word (free, held,
/// held with waiters), as std's own Linux mutex, whose every wait has a deadline. It does not
/// poison: a panic is read from the join.
pub struct LibcMutex<T> {
    word: AtomicU32,
    value: UnsafeCell<T>,
}

// SAFETY: the mutex hands `&mut T` to one thread at a time, so it may be shared between threads
// when `T` may be sent between them, as std's `Mutex<T>` is.
unsafe impl<T: Send> Sync for LibcMutex<T> {}

impl<T> LibcMutex<T> {
    /// Returns a free mutex holding `value`.
    pub(crate) const fn new(value: T) -> Self {
        Self {
            word: AtomicU32::new(word::FREE),
            value: UnsafeCell::new(value),
        }
    }

    /// Takes the mutex if it is free.
    #[inline]
    pub(crate) fn try_lock(&self) -> Option<LibcMutexGuard<'_, T>> {
        word::try_lock(&self.word).then(|| LibcMutexGuard { mutex: self, _not: PhantomData })
    }

    /// Takes the mutex, waiting on `f` until it is free or `f`'s deadline.
    #[inline]
    pub(crate) fn lock_with<C: Clock, K: Kernel>(&self, f: &Until<'_, C, K>) -> Option<LibcMutexGuard<'_, T>> {
        self.try_lock()
            .or_else(|| word::lock_contended(f, &self.word).then(|| LibcMutexGuard { mutex: self, _not: PhantomData }))
    }
}

impl<T> fmt::Debug for LibcMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcMutex { .. }")
    }
}

/// A held [`LibcMutex`]: reads and writes the value; its drop frees the mutex.
#[must_use = "the mutex is freed as soon as the guard is dropped"]
pub struct LibcMutexGuard<'a, T> {
    mutex: &'a LibcMutex<T>,
    /// Sends and shares as `&mut T` does: `Send` when `T` is, `Sync` when `T` is.
    _not: PhantomData<&'a mut T>,
}

impl<'a, T> LibcMutexGuard<'a, T> {
    /// Returns the mutex this guard holds.
    pub(crate) const fn mutex(&self) -> &'a LibcMutex<T> {
        self.mutex
    }

    /// Returns the mutex's word, and forgets the guard without freeing it: the caller frees it.
    pub(crate) fn into_word(self) -> &'a AtomicU32 {
        let word = &self.mutex.word;
        mem::forget(self);
        word
    }

    /// Returns the guard of `mutex`, whose word the caller has just taken.
    pub(crate) const fn taken(mutex: &'a LibcMutex<T>) -> Self {
        Self { mutex, _not: PhantomData }
    }
}

impl<T> Deref for LibcMutexGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: the guard exists only while this thread holds the mutex, so no other reference
        // to the value is live.
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T> DerefMut for LibcMutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as `deref`, and `&mut self` makes this the guard's only reference.
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T> Drop for LibcMutexGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        word::unlock(&Wake, &self.mutex.word);
    }
}

impl<T> fmt::Debug for LibcMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcMutexGuard { .. }")
    }
}

/// A condition variable of [`LibcThreads`](struct@super::LibcThreads): a sequence word each
/// notify moves.
#[derive(Default)]
pub struct LibcCondvar {
    pub(crate) seq: AtomicU32,
}

impl fmt::Debug for LibcCondvar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcCondvar { .. }")
    }
}

/// A barrier of [`LibcThreads`](struct@super::LibcThreads): one futex word, the generation in
/// its high 16 bits and the count in its low 16.
pub struct LibcBarrier {
    pub(crate) word: AtomicU32,
    pub(crate) n: u32,
}

impl fmt::Debug for LibcBarrier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcBarrier").field("n", &self.n).finish_non_exhaustive()
    }
}

/// The kernel's futex with a call's deadline on the world's clock.
pub(crate) struct Until<'a, C: Clock, K: Kernel> {
    pub(crate) os: &'a LibcOs<C, K>,
    pub(crate) deadline: Timestamp,
}

impl<C: Clock, K: Kernel> Futex for Until<'_, C, K> {
    type Word = AtomicU32;

    #[inline]
    #[track_caller]
    fn wait(&self, word: &AtomicU32, expected: u32) -> bool {
        self.os.futex_until(word, expected, self.deadline).is_some()
    }

    #[inline]
    fn wake(&self, word: &AtomicU32, n: u32) {
        raw::futex_wake(word, n);
    }

    #[inline]
    fn passed(&self) -> bool {
        self.os.passed(self.deadline)
    }
}

/// The kernel's futex for a call that only wakes (an unlock, a notify): it never waits.
pub(crate) struct Wake;

impl Futex for Wake {
    type Word = AtomicU32;

    fn wait(&self, _word: &AtomicU32, _expected: u32) -> bool {
        unreachable!("an unlock or a notify never waits")
    }

    #[inline]
    fn wake(&self, word: &AtomicU32, n: u32) {
        raw::futex_wake(word, n);
    }

    fn passed(&self) -> bool {
        unreachable!("an unlock or a notify never waits")
    }
}
