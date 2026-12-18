//! `Observer`: a test's view of every call, in safe code, and the kernel under it.

use core::{
    any::Any,
    cell::RefCell,
    num::NonZeroI32,
    sync::atomic::{AtomicBool, Ordering},
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{Arc, Mutex, PoisonError},
    thread, thread_local,
};

use worldports::{CallEnd, ForkGuard, NO_CODE, Reach, Verdict, asking_convention, errno, errno_of, set_errno};

use crate::{HostForkGuard, Kernel, RawCall, SiteObserver, TypedCall};

/// How a call ended: plain data, worked out before the observer runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ended {
    /// It succeeded.
    Ok,
    /// It failed, with this code.
    Failed(NonZeroI32),
    /// It panicked.
    Panicked,
    /// It was not made: worldports rejected the verdict.
    NotMade,
}

/// Told of every call, site and point of a world made with [`observed!`](crate::observed): system
/// calls, clock calls and library calls alike.
///
/// Every method has a default, and `errno` is as the call left it whatever they do. A test that looks
/// at its observer afterwards gives the world a clone of an `Arc` of it.
///
/// A resource's drop is told as well, under its type's name (`LibcFd::drop`), as a call that must
/// run: one inside another call is told inside it. A call that unwinds is left with
/// [`Ended::Panicked`].
///
/// An observer makes its own calls on `Host`, not on the world it observes: a call on that world
/// would be told to it again, without end.
///
/// **On a thread that is unwinding** a hook is still called: `leave` for the call a panic passes
/// through, and every hook of a drop the unwinding runs. A panic of the observer's there would
/// be the thread's second, which ends the process, so the observed world catches it and the
/// call goes on as if the hook had answered nothing. The first panic is the one the test sees.
/// The caught one is raised by the world's next call on a thread that is not unwinding, or
/// else when the world's last part is dropped on such a thread; its message is printed when it
/// happens. On an unwinding thread a hook's caller is a line of the world's, not the program's.
///
/// **Not told:** `Threads::idle_hint` and `Threads::spin_hint`, the fork guard, a part the test
/// gives by hand, and anything in a forked child: a lock of the observer's that another thread
/// held at the fork stays held there, so the child's calls are made and told to nobody. The
/// drop there of a handle the parent made tells no kernel at all, an observer's or not
/// ([`Kernel`], *Drops in another process*). A worker has no observer either: `Processes::fork_worker_by` answers
/// `WorkerError::Unavailable` in an observed world.
pub trait Observer: Send + Sync + 'static {
    /// Called before a call is made. The answer decides whether it is.
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        let _ = call;
        Verdict::Run
    }
    /// Called after a call that was entered and not refused.
    ///
    /// It is called while the thread unwinds when `end` is [`Ended::Panicked`], and for a drop
    /// that the unwinding runs. An assertion that fails there is caught and raised later, as the
    /// trait's documentation says: it fails the test, and not at this line.
    #[track_caller]
    fn leave(&self, call: &TypedCall<'_>, end: Ended) {
        let _ = (call, end);
    }
    /// Called before a labelled call `entry` at site `site`.
    #[track_caller]
    fn enter_site(&self, site: &'static str, entry: &'static str) {
        let _ = (site, entry);
    }
    /// Called after it.
    #[track_caller]
    fn leave_site(&self) {}
    /// Called when the program reaches a point.
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        let _ = (point, payload);
    }
}

/// The real kernel, told to an observer: what `observed!` puts under a test's world.
#[doc(hidden)]
#[derive(Debug)]
pub struct Observed<O>(Arc<Told<O>>, HostForkGuard);

/// An observer, and the first panic of its own that was caught on an unwinding thread.
#[derive(Debug)]
struct Told<O> {
    observer: O,
    caught: Mutex<Option<Box<dyn Any + Send>>>,
    /// Whether `caught` holds a panic: read at every hook, so that none takes the lock for it.
    has_caught: AtomicBool,
}

impl<O> Told<O> {
    /// Keeps `panic`, the observer's, unless an earlier one is kept.
    fn keep(&self, panic: Box<dyn Any + Send>) {
        self.caught.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(panic);
        self.has_caught.store(true, Ordering::Release);
    }

    /// Raises the panic that was kept, if one was.
    fn raise_caught(&self) {
        if self.has_caught.swap(false, Ordering::AcqRel)
            && let Some(panic) = self.caught.lock().unwrap_or_else(PoisonError::into_inner).take()
        {
            resume_unwind(panic);
        }
    }
}

impl<O> Drop for Told<O> {
    fn drop(&mut self) {
        // No lock is taken: in a forked child another thread may have held it at the fork.
        if let Some(panic) = self.caught.get_mut().unwrap_or_else(PoisonError::into_inner).take()
            && !thread::panicking()
        {
            resume_unwind(panic);
        }
    }
}

/// Calls the observer's hook `$hook` for `$observed`. On a thread that is unwinding, a panic of
/// the hook's is kept and `$otherwise` is its answer; on any other, a panic kept earlier is raised
/// first. The hook is written twice so that it is called from a function that tracks its caller
/// where it can be: a closure does not.
macro_rules! tell {
    ($observed:expr, $hook:expr, $otherwise:expr) => {
        if thread::panicking() {
            catch_unwind(AssertUnwindSafe(|| $hook)).unwrap_or_else(|panic| {
                $observed.0.keep(panic);
                $otherwise
            })
        } else {
            $observed.0.raise_caught();
            $hook
        }
    };
}

impl<O> Clone for Observed<O> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0), self.1)
    }
}

impl<O: Observer> Observed<O> {
    /// Returns the real kernel, told to `observer`.
    #[must_use]
    pub fn new(observer: O) -> Self {
        let told = Told {
            observer,
            caught: Mutex::new(None),
            has_caught: AtomicBool::new(false),
        };
        Self(Arc::new(told), HostForkGuard::new())
    }

    /// Asks the observer whether `call` is made, and answers as [`Kernel::enter`] does.
    #[track_caller]
    fn entered(&self, call: &TypedCall<'_>) -> io::Result<()> {
        let observer = &self.0.observer;
        match observer.enter(call) {
            Verdict::Run => Ok(()),
            _ if call.must_run() => {
                call.ignored();
                Ok(())
            }
            Verdict::Refuse(code) if call.allows(Verdict::Refuse(code)) => Err(io::Error::from_raw_os_error(code.get())),
            // A second panic would end the process: the call is made.
            _ if thread::panicking() => Ok(()),
            verdict => {
                if matches!(verdict, Verdict::RunThenReport(_)) {
                    observer.leave(call, Ended::NotMade);
                }
                call.reject(verdict)
            }
        }
    }

    /// Returns whether the observer is told nothing now: while a convention is asked, and in a
    /// forked child, where a lock of the observer's that another thread held at the fork stays
    /// held.
    fn silent(&self) -> bool {
        asking_convention() || self.1.is_forked()
    }
}

/// An observer the test keeps a handle to: `observed! { observer: second.clone() }`.
impl<O: Observer> Observer for Arc<O> {
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        O::enter(self, call)
    }
    #[track_caller]
    fn leave(&self, call: &TypedCall<'_>, end: Ended) {
        O::leave(self, call, end);
    }
    #[track_caller]
    fn enter_site(&self, site: &'static str, entry: &'static str) {
        O::enter_site(self, site, entry);
    }
    #[track_caller]
    fn leave_site(&self) {
        O::leave_site(self);
    }
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        O::reach_point(self, point, payload);
    }
}

/// A site this thread is at, and the calls of its entry that are open.
struct AtSite {
    site: &'static str,
    entry: &'static str,
    /// 0 until the labelled call enters, then 1, and more for calls of the same entry inside it.
    open: u32,
}
thread_local! {
    /// The sites this thread is at. A system call's own kernel hooks are not told its site, so the
    /// kernel under an observer remembers it.
    static SITES: RefCell<Vec<AtSite>> = const { RefCell::new(vec![]) };
}

/// Works on this thread's sites, or answers `None` in a thread-local's destructor that runs after
/// they are gone.
fn with_sites<T>(f: impl FnOnce(&mut Vec<AtSite>) -> T) -> Option<T> {
    SITES.try_with(|sites| f(&mut sites.borrow_mut())).ok()
}

/// Returns the system call `call` with its site, as it enters.
fn entering<'a>(call: &TypedCall<'a>) -> TypedCall<'a> {
    with_sites(|sites| match sites.last_mut() {
        Some(at) if at.entry == call.entry() => {
            at.open += 1;
            if at.open == 1 { call.labelled(at.site) } else { *call }
        }
        _ => *call,
    })
    .unwrap_or(*call)
}
/// Returns the system call `call` with its site, as it leaves.
fn leaving<'a>(call: &TypedCall<'a>) -> TypedCall<'a> {
    with_sites(|sites| match sites.last_mut() {
        Some(at) if call.nests() && at.entry == call.entry() && at.open > 0 => {
            at.open -= 1;
            if at.open == 0 { call.labelled(at.site) } else { *call }
        }
        _ => *call,
    })
    .unwrap_or(*call)
}

/// Puts `errno` back when dropped, also when the observer panics.
struct KeepErrno(i32);
impl KeepErrno {
    fn new() -> Self {
        Self(errno())
    }
}
impl Drop for KeepErrno {
    fn drop(&mut self) {
        set_errno(self.0);
    }
}

impl<O: Observer> SiteObserver for Observed<O> {
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict {
        if self.silent() {
            return Verdict::Run;
        }
        let _errno = KeepErrno::new();
        tell!(self, self.0.observer.enter(call), Verdict::Run)
    }
    #[track_caller]
    fn leave_call(&self, call: &TypedCall<'_>, end: CallEnd<'_>) {
        if self.silent() {
            return;
        }
        let _errno = KeepErrno::new();
        let ended = match end.failure() {
            Some(code) => Ended::Failed(code),
            None if !end.made() => Ended::NotMade,
            None if end.unwound() => Ended::Panicked,
            None => Ended::Ok,
        };
        tell!(self, self.0.observer.leave(call, ended), ());
    }
    #[track_caller]
    fn enter_site(&self, site: &'static str, entry: &'static str) {
        if !self.silent() {
            let _errno = KeepErrno::new();
            tell!(self, self.0.observer.enter_site(site, entry), ());
            with_sites(|sites| sites.push(AtSite { site, entry, open: 0 }));
        }
    }
    #[track_caller]
    fn leave_site(&self) {
        if !self.silent() {
            let _errno = KeepErrno::new();
            with_sites(Vec::pop);
            tell!(self, self.0.observer.leave_site(), ());
        }
    }
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        if !self.silent() {
            let _errno = KeepErrno::new();
            tell!(self, self.0.observer.reach_point(point, payload), ());
        }
    }
}

// SAFETY: every call is the real one; `enter` only refuses.
unsafe impl<O: Observer> Kernel for Observed<O> {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        if self.silent() {
            return Ok(());
        }
        let _errno = KeepErrno::new();
        let call = &entering(call);
        tell!(self, self.entered(call), Ok(()))
    }
    #[track_caller]
    fn leave(&self, call: &TypedCall<'_>, outcome: Result<(), &io::Error>) {
        if self.silent() {
            return;
        }
        let _errno = KeepErrno::new();
        let call = &leaving(call);
        let ended = match outcome {
            Ok(()) => Ended::Ok,
            Err(e) => Ended::Failed(errno_of(e).and_then(NonZeroI32::new).unwrap_or(NO_CODE)),
        };
        tell!(self, self.0.observer.leave(call, ended), ());
    }
    fn leave_unwound(&self, call: &TypedCall<'_>) {
        if !self.silent() {
            let _errno = KeepErrno::new();
            let call = &leaving(call);
            tell!(self, self.0.observer.leave(call, Ended::Panicked), ());
        }
    }
}
