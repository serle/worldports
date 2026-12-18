//! `Host`'s threads, `LibcThreads`: std's threads with a deadline on every wait, std's atomics,
//! and a futex mutex, condition variable and barrier.

mod join;
#[cfg(test)]
mod join_tests;
#[cfg(test)]
mod last_look_tests;
mod lock;
#[cfg(all(test, worldports_loom))]
pub(crate) mod loom_models;
#[cfg(test)]
mod tests;
pub(crate) mod word;

use core::{
    fmt, hint,
    num::NonZeroUsize,
    ptr,
    sync::atomic::{self, AtomicU32, Ordering::Acquire},
};
use std::{format, io, os::fd::BorrowedFd, path::PathBuf, thread};

use self::join::Pidfd;
pub use self::join::{LibcJoinHandle, LibcThread};
pub use self::lock::{LibcBarrier, LibcCondvar, LibcMutex, LibcMutexGuard};
pub(crate) use self::lock::{Until, Wake};
#[cfg(feature = "tokio")]
use crate::TokioClock;
use crate::{
    DlLoader, Kernel, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, Linux, ManualClock, PosixShm, StdEnv, StdFs, SystemClock, TypedCall,
    kernel::{Entered, RawCall, refused, sure},
    linux::os as raw,
};
use worldports::{Cells, Clock, Env, NoThreads, PerProcess, Scheduled, SystemCall, Threads, Timestamp, Word, threads_calls};

/// [`Host`](struct@crate::Host)'s threads: std's threads, std's atomics, and a mutex, condition
/// variable and barrier whose every wait has a deadline, over kernel `K` ([`Linux`] by default)
/// with the world's clock `C`.
///
/// It is the system calls part, [`LibcOs`], seen as threads: its deadlines are read on that
/// part's clock and its kernel calls go through that part's kernel. Zero-sized over
/// [`SystemClock`] and [`Linux`]. The lock and atomic types do not depend on `C` or `K`.
///
/// ```
/// use std::{sync::Arc, time::Duration};
///
/// use worldports::prelude::*;
/// use worldports_host::Host;
///
/// let threads = Host.threads();
/// let book = Arc::new(threads.mutex(Vec::<f64>::new()));
/// let deadline = Host.clock().now() + Duration::from_secs(5);
/// let (t, theirs) = (threads.clone(), Arc::clone(&book));
/// let mut h = threads.spawn("spx-quotes", move || {
///     t.lock_by(&theirs, deadline).expect("the lock in time").push(5912.25);
/// })?;
/// threads.join_by(&mut h, deadline)?.expect("joined in time").expect("no panic");
/// assert_eq!(*threads.lock(&book).expect("free"), [5912.25]);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
pub struct LibcThreads<C: Clock = SystemClock, K: Kernel = Linux> {
    os: LibcOs<C, K>,
}

/// [`LibcThreads`](struct@LibcThreads) over [`SystemClock`] and [`Linux`], as a value:
/// `threads: LibcThreads`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `threads: LibcThreads`")]
pub const LibcThreads: LibcThreads = LibcThreads {
    os: LibcOs::with_kernel(SystemClock, Linux),
};

const _: () = assert!(size_of::<LibcThreads>() == 0, "`LibcThreads` is zero-sized over the system clock and Linux");

impl<C: Clock> LibcThreads<C> {
    /// Returns the threads on [`Linux`] reading deadlines on `clock`: what `parts!` builds from
    /// the world's clock.
    #[inline]
    #[must_use]
    pub const fn reading(clock: C) -> Self {
        Self { os: LibcOs::reading(clock) }
    }
}

impl<C: Clock, K: Kernel> LibcThreads<C, K> {
    /// Returns the threads over `kernel`, reading deadlines on `clock`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(clock: C, kernel: K) -> Self {
        Self {
            os: LibcOs::with_kernel(clock, kernel),
        }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        self.os.kernel()
    }

    /// Lends the system calls part `os` as the threads over its clock and kernel, for as long as
    /// it lives.
    #[inline]
    pub(crate) const fn lend(os: &LibcOs<C, K>) -> &Self {
        // SAFETY: `LibcThreads<C, K>` is `#[repr(transparent)]` over its one field, a
        // `LibcOs<C, K>`, so a valid, aligned reference to one is a reference to the other, for
        // the same lifetime.
        unsafe { &*ptr::from_ref(os).cast::<Self>() }
    }

    /// The futex with `deadline` on this part's clock.
    const fn until(&self, deadline: Timestamp) -> Until<'_, C, K> {
        Until { os: &self.os, deadline }
    }

    /// Makes typed call `C2` (`threads.spawn`): tells the kernel it starts, runs `body`, tells
    /// the kernel how it ended.
    #[inline]
    #[track_caller]
    fn typed<C2: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::system::<C2>(detail);
        self.kernel().enter(&info)?;
        let entered = Entered::new(self.kernel(), &info);
        let answer = body();
        entered.leave(answer.as_ref().map(drop));
        answer
    }

    /// Makes typed call `C2`, which cannot fail (`threads.lock`), around `body`.
    #[inline(always)]
    #[track_caller]
    fn told<C2: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> T) -> T {
        sure::<K, C2, T>(self.kernel(), detail, body)
    }

    /// `join`'s and `join_by`'s end once the done word is set: waits (`deadline`) or looks
    /// (`None`) for the thread pidfd, then joins.
    fn join_done<R>(&self, h: &mut LibcJoinHandle<R, K>, deadline: Option<Timestamp>) -> io::Result<Option<thread::Result<R>>> {
        match h.pidfd() {
            Pidfd::Refused => return Err(refused(RawCall::PidfdOpenThread)),
            Pidfd::Open(fd) => {
                // SAFETY: the handle keeps the pidfd open until `finish` takes it out of its slot,
                // after this borrow ends.
                let fd = unsafe { BorrowedFd::borrow_raw(fd) };
                let ready = match deadline {
                    Some(d) => self.os.wait_ready(fd, libc::POLLIN, d)?,
                    None => self.os.wait_ready(fd, libc::POLLIN, Timestamp::ZERO)?,
                };
                if !ready {
                    return Ok(None);
                }
            }
            // With no pidfd, a plain join looks for the thread's task instead: std's `join` would
            // wait out its C destructors, and a look never waits.
            Pidfd::None if deadline.is_none() && self.task_alive(h.tid())? => return Ok(None),
            Pidfd::None => {}
        }
        Ok(Some(h.finish()))
    }

    /// Whether the thread `tid` of this process still has its task (`/proc/self/task/<tid>`),
    /// which the kernel removes once the thread has fully exited.
    fn task_alive(&self, tid: i32) -> io::Result<bool> {
        let path = PathBuf::from(format!("/proc/self/task/{tid}"));
        match self.kernel().openat(None, &path, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0) {
            Ok(fd) => {
                let _ = self.kernel().close(fd);
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

impl<C: Clock, K: Kernel> fmt::Debug for LibcThreads<C, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcThreads")
    }
}

/// The longest thread name the kernel keeps, in bytes, without its NUL.
const NAME_MAX: usize = 15;

impl<C: Clock, K: Kernel> Threads for LibcThreads<C, K> {
    type JoinHandle<R: Send + 'static> = LibcJoinHandle<R, K>;
    type Thread = LibcThread;
    type Atomic<V: Word> = V::Std;
    type AtomicBool = atomic::AtomicBool;
    type AtomicPtr<T: 'static> = atomic::AtomicPtr<T>;
    type Mutex<T: Send> = LibcMutex<T>;
    type MutexGuard<'a, T: Send + 'a> = LibcMutexGuard<'a, T>;
    type Condvar = LibcCondvar;
    type Barrier = LibcBarrier;

    #[track_caller]
    fn spawn<F, R>(&self, name: &str, f: F) -> io::Result<LibcJoinHandle<R, K>>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        self.typed::<threads_calls::Spawn, _>(&|out| write!(out, "{name:?}"), || {
            if name.len() > NAME_MAX || name.contains('\0') {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a thread name is at most 15 bytes, with no NUL"));
            }
            if !self.kernel().admits_real(RawCall::Clone3) {
                return Err(refused(RawCall::Clone3));
            }
            join::start(self.kernel(), name, f)
        })
    }

    #[inline]
    fn thread_of<R: Send + 'static>(&self, h: &LibcJoinHandle<R, K>) -> LibcThread {
        h.thread.clone()
    }

    #[inline]
    fn current(&self) -> LibcThread {
        LibcThread::current()
    }

    #[track_caller]
    fn join<R: Send + 'static>(&self, h: &mut LibcJoinHandle<R, K>) -> io::Result<Option<thread::Result<R>>> {
        let t = h.thread.clone();
        self.typed::<threads_calls::Join, _>(&|out| write!(out, "{t:?}"), || {
            h.check()?;
            if !h.done() {
                return Ok(None);
            }
            self.join_done(h, None)
        })
    }

    #[track_caller]
    fn join_by<R: Send + 'static>(&self, h: &mut LibcJoinHandle<R, K>, deadline: Timestamp) -> io::Result<Option<thread::Result<R>>> {
        let t = h.thread.clone();
        self.typed::<threads_calls::JoinBy, _>(&|out| write!(out, "{t:?} by {deadline}"), || {
            h.check()?;
            while !h.done() {
                if self.os.passed(deadline) {
                    return Ok(None);
                }
                self.os.admit_wait(RawCall::FutexWait)?;
                self.os.futex_until(h.done_word(), 0, deadline);
            }
            self.join_done(h, Some(deadline))
        })
    }

    #[track_caller]
    fn park_by(&self, deadline: Timestamp) -> Option<()> {
        self.told::<threads_calls::ParkBy, _>(&|f| write!(f, "by {deadline}"), || {
            let me = LibcThread::current();
            let permit = &me.0.permit;
            loop {
                if permit.swap(0, Acquire) == 1 {
                    return Some(());
                }
                if self.os.passed(deadline) {
                    return None;
                }
                self.os.futex_until(permit, 0, deadline);
            }
        })
    }

    #[inline]
    #[track_caller]
    fn unpark(&self, t: &LibcThread) {
        self.told::<threads_calls::Unpark, _>(&|f| write!(f, "{t:?}"), || {
            if t.0.permit.swap(1, atomic::Ordering::Release) == 0 {
                raw::futex_wake(&t.0.permit, 1);
            }
        });
    }

    #[track_caller]
    fn yield_now(&self) {
        self.told::<threads_calls::YieldNow, _>(&|_| Ok(()), || self.kernel().sched_yield());
    }

    #[inline(always)]
    fn idle_hint(&self) {}

    #[inline]
    fn spin_hint(&self) {
        hint::spin_loop();
    }

    #[inline]
    fn mutex<T: Send>(&self, value: T) -> LibcMutex<T> {
        LibcMutex::new(value)
    }

    #[inline]
    #[track_caller]
    fn lock<'a, T: Send + 'a>(&self, m: &'a LibcMutex<T>) -> Option<LibcMutexGuard<'a, T>> {
        self.told::<threads_calls::Lock, _>(&|_| Ok(()), || m.try_lock())
    }

    #[inline]
    #[track_caller]
    fn lock_by<'a, T: Send + 'a>(&self, m: &'a LibcMutex<T>, deadline: Timestamp) -> Option<LibcMutexGuard<'a, T>> {
        self.told::<threads_calls::LockBy, _>(&|f| write!(f, "by {deadline}"), || m.lock_with(&self.until(deadline)))
    }

    #[inline]
    fn condvar(&self) -> LibcCondvar {
        LibcCondvar::default()
    }

    #[track_caller]
    fn condvar_wait_by<'a, T: Send + 'a>(&self, cv: &LibcCondvar, guard: LibcMutexGuard<'a, T>, deadline: Timestamp) -> Option<LibcMutexGuard<'a, T>> {
        self.told::<threads_calls::CondvarWaitBy, _>(&|f| write!(f, "by {deadline}"), || {
            let mutex = guard.mutex();
            let word = guard.into_word();
            word::condvar_wait(&self.until(deadline), &cv.seq, word).then(|| LibcMutexGuard::taken(mutex))
        })
    }

    #[inline]
    #[track_caller]
    fn condvar_notify_one(&self, cv: &LibcCondvar) {
        self.told::<threads_calls::CondvarNotifyOne, _>(&|_| Ok(()), || word::notify(&Wake, &cv.seq, 1));
    }

    #[inline]
    #[track_caller]
    fn condvar_notify_all(&self, cv: &LibcCondvar) {
        self.told::<threads_calls::CondvarNotifyAll, _>(&|_| Ok(()), || word::notify(&Wake, &cv.seq, u32::MAX));
    }

    fn barrier(&self, n: NonZeroUsize) -> LibcBarrier {
        let n = u32::try_from(n.get()).ok().filter(|&n| n <= word::BARRIER_MAX);
        let n = n.unwrap_or_else(|| panic!("a barrier counts at most {} threads", word::BARRIER_MAX));
        LibcBarrier { word: AtomicU32::new(0), n }
    }

    #[track_caller]
    fn barrier_wait_by(&self, b: &LibcBarrier, deadline: Timestamp) -> Option<bool> {
        self.told::<threads_calls::BarrierWaitBy, _>(&|f| write!(f, "by {deadline}"), || word::barrier_wait(&self.until(deadline), &b.word, b.n))
    }
}

/// Every `Host` part is scheduled by real threads over any clock and kernel, and by `NoThreads`.
macro_rules! scheduled_by_real_threads {
    ($( [$($g:tt)*] $part:ty ),* $(,)?) => {$(
        impl<$($g)* C2: Clock, K2: Kernel> Scheduled<LibcThreads<C2, K2>> for $part {}
        impl<$($g)*> Scheduled<NoThreads> for $part {}
    )*};
}

scheduled_by_real_threads! {
    [] SystemClock,
    [] ManualClock,
    [K: Kernel,] StdFs<K>,
    [K: Kernel,] StdEnv<K>,
    [K: Kernel,] DlLoader<K>,
    [C: Clock, K: Kernel,] LibcOs<C, K>,
    [C: Clock, K: Kernel,] LibcNet<C, K>,
    [C: Clock, K: Kernel, E: Env + 'static,] LibcProcesses<C, K, E>,
    [C: Clock, K: Kernel,] LibcSignals<C, K>,
    [K: Kernel,] PosixShm<K>,
    [K: Kernel,] LibcRandom<K>,
    [C: Clock, K: Kernel,] LibcThreads<C, K>,
}

#[cfg(feature = "tokio")]
scheduled_by_real_threads! { [] TokioClock }

/// The process's cells sit beside real threads over any clock and kernel (the contract marks
/// them for `NoThreads`).
impl<C: Clock, K: Kernel> Scheduled<LibcThreads<C, K>> for Cells<PerProcess> {}
