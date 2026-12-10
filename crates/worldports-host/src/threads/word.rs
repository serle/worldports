//! The lock algorithms of `LibcThreads`, written once over a 32-bit word and a futex: the mutex's
//! three states, the condition variable's sequence word, and the barrier's generation and count.
//! `Host` runs them over the kernel's futex; the loom models run them over an emulated one.

use core::sync::atomic::{
    AtomicU32, Ordering,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

/// The mutex is free.
pub(crate) const FREE: u32 = 0;
/// The mutex is held, and no thread waits for it.
pub(crate) const HELD: u32 = 1;
/// The mutex is held, and a thread may wait for it: its unlock wakes one.
pub(crate) const CONTENDED: u32 = 2;

/// The most threads a barrier counts: its count is the word's low 16 bits.
pub(crate) const BARRIER_MAX: u32 = 0xFFFF;
/// One generation of a barrier's word: the generation is its high 16 bits.
const GENERATION: u32 = 0x1_0000;

/// The atomic operations the algorithms use on a 32-bit word.
pub(crate) trait Word32 {
    /// Loads the word.
    fn load(&self, order: Ordering) -> u32;
    /// Stores `v`, and returns the previous value.
    fn swap(&self, v: u32, order: Ordering) -> u32;
    /// Stores `new` if the word is `current`.
    fn compare_exchange(&self, current: u32, new: u32, success: Ordering, failure: Ordering) -> Result<u32, u32>;
    /// Adds `v`, wrapping, and returns the previous value.
    fn fetch_add(&self, v: u32, order: Ordering) -> u32;
}

/// A futex over a word, with the deadline of the call that waits on it.
pub(crate) trait Futex {
    /// The word it waits on.
    type Word: Word32;
    /// Sleeps while `word` is `expected`, until a wake or the deadline: `false` only when the
    /// deadline passed with no wake. It may return spuriously.
    fn wait(&self, word: &Self::Word, expected: u32) -> bool;
    /// Wakes up to `n` threads sleeping on `word`.
    fn wake(&self, word: &Self::Word, n: u32);
    /// Whether the deadline has passed.
    fn passed(&self) -> bool;
}

/// Takes the mutex if it is free.
#[inline]
pub(crate) fn try_lock(word: &impl Word32) -> bool {
    word.compare_exchange(FREE, HELD, Acquire, Relaxed).is_ok()
}

/// Takes the mutex, sleeping until it is free or the deadline: whether it took it.
///
/// A woken waiter tries the word before it reads the deadline: the kernel reports a wake that
/// raced a timeout as a wake, and a waiter that gave up first would spend the only wake while
/// the next waiter slept on a free lock.
#[cold]
pub(crate) fn lock_contended<F: Futex>(f: &F, word: &F::Word) -> bool {
    loop {
        if word.swap(CONTENDED, Acquire) == FREE {
            return true;
        }
        if f.passed() {
            return false;
        }
        f.wait(word, CONTENDED);
    }
}

/// Frees the mutex, waking one waiter if the word says one may wait.
#[inline]
pub(crate) fn unlock<F: Futex>(f: &F, word: &F::Word) {
    if word.swap(FREE, Release) == CONTENDED {
        f.wake(word, 1);
    }
}

/// Waits on the condition variable `seq` with the mutex `mutex` held, frees it, and takes it
/// again by the deadline: whether it holds the mutex at the end.
///
/// The sequence word is read before the unlock, so a notify between the two is seen. A waiter
/// that gives up after the word moved passes one notify on, since it may have been meant for it.
pub(crate) fn condvar_wait<F: Futex>(f: &F, seq: &F::Word, mutex: &F::Word) -> bool {
    let seen = seq.load(Relaxed);
    unlock(f, mutex);
    if f.wait(seq, seen) && (try_lock(mutex) || lock_contended(f, mutex)) {
        return true;
    }
    if seq.load(Relaxed) != seen {
        notify(f, seq, 1);
    }
    false
}

/// Wakes up to `n` waiters of the condition variable `seq`.
#[inline]
pub(crate) fn notify<F: Futex>(f: &F, seq: &F::Word, n: u32) {
    seq.fetch_add(1, Relaxed);
    f.wake(seq, n);
}

/// Arrives at the barrier `word` of `n` threads and waits for its generation until the deadline:
/// `Some(true)` to the arrival that completes it, `Some(false)` to the others, `None` once the
/// caller has left the count at the deadline.
///
/// Arrival and leave are each one compare-exchange: the last arrival resets the count and moves
/// the generation at once, and a leave lowers the count only while the generation is unchanged,
/// so a generation never completes one short and a released thread never answers `None`.
pub(crate) fn barrier_wait<F: Futex>(f: &F, word: &F::Word, n: u32) -> Option<bool> {
    let mut now = word.load(Acquire);
    let arrived = loop {
        let last = (now & BARRIER_MAX) + 1 == n;
        let next = if last { (now & !BARRIER_MAX).wrapping_add(GENERATION) } else { now + 1 };
        match word.compare_exchange(now, next, AcqRel, Acquire) {
            Ok(_) if last => {
                f.wake(word, u32::MAX);
                return Some(true);
            }
            Ok(_) => break next,
            Err(actual) => now = actual,
        }
    };
    let generation = arrived & !BARRIER_MAX;
    let mut now = arrived;
    loop {
        if now & !BARRIER_MAX != generation {
            return Some(false);
        }
        if f.passed() {
            match word.compare_exchange(now, now - 1, AcqRel, Acquire) {
                Ok(_) => return None,
                Err(actual) => {
                    now = actual;
                    continue;
                }
            }
        }
        f.wait(word, now);
        now = word.load(Acquire);
    }
}

impl Word32 for AtomicU32 {
    #[inline(always)]
    fn load(&self, order: Ordering) -> u32 {
        Self::load(self, order)
    }
    #[inline(always)]
    fn swap(&self, v: u32, order: Ordering) -> u32 {
        Self::swap(self, v, order)
    }
    #[inline(always)]
    fn compare_exchange(&self, current: u32, new: u32, success: Ordering, failure: Ordering) -> Result<u32, u32> {
        Self::compare_exchange(self, current, new, success, failure)
    }
    #[inline(always)]
    fn fetch_add(&self, v: u32, order: Ordering) -> u32 {
        Self::fetch_add(self, v, order)
    }
}
