//! `Host`'s signals, `LibcSignals`: subscriptions through the process's signal table and its
//! handler, and the sends, the mask and the actions through the kernel.

mod handler;
#[cfg(all(test, worldports_loom))]
mod loom_models;
mod subscription;
mod table;

use core::{
    fmt,
    num::NonZeroU32,
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};
use std::{
    format,
    io::{self, IoSliceMut},
    os::fd::{BorrowedFd, IntoRawFd},
};

pub use self::subscription::LibcSubscription;
use crate::{
    HostForkGuard, Kernel, LibcOs, Linux, SystemClock, TypedCall,
    kernel::{Entered, RawCall},
};
use worldports::{
    AltStack, AsPidfd, Clock, Disposition, EventfdFlags, MaskHow, Pgid, Pid, RwFlags, SigAction, SigActionFlags, SigHandler, Signal, SignalSet, Signals, SystemCall, Tid, Timestamp, signals_calls,
};

/// [`Host`](struct@crate::Host)'s signals over kernel `K` ([`Linux`] by default), with the
/// world's clock `C`, on which a wait's deadline is read.
///
/// It is the system calls part, [`LibcOs`], seen as the signals part. A subscription claims one
/// of the process's 64 slots, and the signal's handler, installed at its first subscription and
/// never removed, counts each delivery in every slot claimed for it, then writes the slot's
/// eventfd: so a subscription works whatever any thread's signal mask is. Zero-sized over
/// [`SystemClock`] and [`Linux`].
///
/// ```
/// use std::time::Duration;
///
/// use worldports::{Signal, Signals, prelude::*};
/// use worldports_host::Host;
///
/// let s = Host.signals();
/// let usr1 = s.subscribe(Signal::USR1)?;
/// s.raise(Signal::USR1)?;
/// let deadline = Host.clock().now() + Duration::from_secs(5);
/// assert!(s.recv_by(&usr1, deadline)?.is_some());
/// assert_eq!(s.recv(&usr1)?, None);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
pub struct LibcSignals<C: Clock = SystemClock, K: Kernel = Linux> {
    os: LibcOs<C, K>,
}

/// [`LibcSignals`](struct@LibcSignals) over [`SystemClock`] and [`Linux`], as a value:
/// `signals: LibcSignals`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `signals: LibcSignals`")]
pub const LibcSignals: LibcSignals = LibcSignals {
    os: LibcOs::with_kernel(SystemClock, Linux),
};

const _: () = assert!(size_of::<LibcSignals>() == 0, "`LibcSignals` is zero-sized over the system clock and Linux");

/// The generation of the next claim, so a claim is never mistaken for an earlier one of its slot.
static GENERATION: AtomicU32 = AtomicU32::new(0);

/// `InvalidInput` for a number that names no signal or one the C library keeps (32 and 33).
fn named(sig: Signal) -> io::Result<()> {
    match sig.raw() {
        1..=31 | 34..=64 => Ok(()),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "not a signal a program may handle")),
    }
}

/// `InvalidInput` for the numbers the C library keeps (32 and 33, its thread cancel and set-id
/// signals): sent to a thread they cancel it, or end the process before the library installs
/// its handler. Every other number goes to the kernel, which judges it.
fn sendable(sig: Signal) -> io::Result<()> {
    match sig.raw() {
        32 | 33 => Err(io::Error::new(io::ErrorKind::InvalidInput, "the C library keeps signals 32 and 33")),
        _ => Ok(()),
    }
}

/// `InvalidInput` for a signal whose action cannot change (`KILL`, `STOP`), or one [`named`]
/// refuses.
fn catchable(sig: Signal) -> io::Result<()> {
    named(sig)?;
    if sig == Signal::KILL || sig == Signal::STOP {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "KILL and STOP cannot be caught or ignored"));
    }
    Ok(())
}

/// `AlreadyExists` for a signal the world's handler catches: its subscriptions rely on it.
fn not_subscribed(current: &SigAction) -> io::Result<()> {
    match current.handler {
        SigHandler::Action(f) if handler::is_ours(f) => Err(io::Error::new(io::ErrorKind::AlreadyExists, "the signal is subscribed to")),
        _ => Ok(()),
    }
}

impl<C: Clock> LibcSignals<C> {
    /// Returns the signals part on [`Linux`] reading deadlines on `clock`: what `parts!` builds
    /// from the world's clock.
    #[inline]
    #[must_use]
    pub const fn reading(clock: C) -> Self {
        Self { os: LibcOs::reading(clock) }
    }
}

impl<C: Clock, K: Kernel> LibcSignals<C, K> {
    /// Returns the signals part over `kernel`, reading deadlines on `clock`.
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

    /// Lends the system calls part `os` as the signals part over its clock and kernel, for as
    /// long as it lives.
    #[inline]
    pub(crate) const fn lend(os: &LibcOs<C, K>) -> &Self {
        // SAFETY: `LibcSignals<C, K>` is `#[repr(transparent)]` over its one field, a
        // `LibcOs<C, K>`, so a valid, aligned reference to one is a reference to the other, for
        // the same lifetime.
        unsafe { &*ptr::from_ref(os).cast::<Self>() }
    }

    /// Makes typed call `M` (`signals.subscribe`): tells the kernel it starts, runs `body`, tells
    /// the kernel how it ended. The detail is written only when the kernel asks.
    #[inline(always)]
    #[track_caller]
    fn typed<M: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::system::<M>(detail);
        self.kernel().enter(&info)?;
        let entered = Entered::new(self.kernel(), &info);
        let answer = body();
        entered.leave(answer.as_ref().map(drop));
        answer
    }

    /// The action installed for `sig`, read with no new one.
    fn current(&self, sig: Signal) -> io::Result<SigAction> {
        // SAFETY: no action is given, so nothing is installed: a read.
        unsafe { self.kernel().sigaction(sig, None) }
    }

    /// Clears the eventfd `fd`'s count without waiting, whatever its file flags say
    /// (`preadv2` with `RWF_NOWAIT`, which an eventfd honours).
    fn drain(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        let mut count = [0; 8];
        match self.kernel().preadv2(fd, &mut [IoSliceMut::new(&mut count)], None, RwFlags::NOWAIT) {
            Ok(8) => Ok(()),
            Ok(n) => Err(io::Error::new(io::ErrorKind::InvalidData, format!("an eventfd read answered {n} bytes, not 8"))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Subscribes to `sig`: a slot reserved, its eventfd published if it has none and drained,
    /// then the handler installed if it is not already, and only then the slot claimed, so the
    /// handler is in place before any claim and a refusal at any step leaves the signal's action
    /// as it was. The current action is read, then the handler installed: an action another
    /// thread installs between the two is replaced.
    fn subscribed(&self, sig: Signal) -> io::Result<LibcSubscription<K>> {
        catchable(sig)?;
        if [Signal::SEGV, Signal::BUS, Signal::FPE, Signal::ILL].contains(&sig) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a fault signal is a crash, not a message"));
        }
        let k = self.kernel();
        // The handler writes the number the table holds: a real handler writing a simulated
        // eventfd's number would write whatever descriptor holds that number for real.
        if k.admits_real(RawCall::Sigaction) != k.admits_real(RawCall::Eventfd2) {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "the kernel admits a real `sigaction` and `eventfd2` unlike"));
        }
        handler::arm()?;
        let guard = HostForkGuard::new();
        let install = match self.current(sig)?.handler {
            SigHandler::Action(f) if handler::is_ours(f) => false,
            SigHandler::Handler(_) | SigHandler::Action(_) => {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "a handler not of this world owns the signal"));
            }
            SigHandler::Default | SigHandler::Ignore => true,
        };
        let slots = handler::slots();
        let i = table::reserve(slots).ok_or_else(|| io::Error::new(io::ErrorKind::QuotaExceeded, "every signal subscription slot is taken"))?;
        let slot = &slots[i];
        let ready = table::publish(slot, || k.eventfd2(0, EventfdFlags::empty()).map(IntoRawFd::into_raw_fd))
            .and_then(|fd| {
                // SAFETY: the slot's published eventfd, never closed in this process.
                self.drain(unsafe { BorrowedFd::borrow_raw(fd) }).map(|()| fd)
            })
            .and_then(|fd| {
                if install {
                    let ours = SigAction {
                        handler: SigHandler::Action(handler::on_signal),
                        mask: SignalSet::EMPTY,
                        flags: SigActionFlags::RESTART | SigActionFlags::ONSTACK,
                    };
                    // SAFETY: `on_signal` makes only atomic operations and one `write(2)`, all
                    // async-signal-safe, saves and restores `errno`, and is a static function.
                    unsafe { k.sigaction(sig, Some(ours)) }?;
                }
                Ok(fd)
            });
        let fd = match ready {
            Ok(fd) => fd,
            Err(e) => {
                table::unreserve(slot);
                return Err(e);
            }
        };
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        table::claim(slot, sig.raw(), generation);
        Ok(LibcSubscription::new(i, sig, generation, fd, guard, k.clone()))
    }

    /// Drains `sub`'s eventfd, then takes its count: a delivery after the drain leaves the
    /// eventfd readable for a count not yet taken.
    fn received(&self, sub: &LibcSubscription<K>) -> io::Result<Option<NonZeroU32>> {
        self.drain(sub.eventfd()?)?;
        Ok(sub.take())
    }
}

impl<C: Clock, K: Kernel> fmt::Debug for LibcSignals<C, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcSignals")
    }
}

impl<C: Clock, K: Kernel> Signals for LibcSignals<C, K> {
    type Subscription = LibcSubscription<K>;

    #[track_caller]
    fn subscribe(&self, sig: Signal) -> io::Result<LibcSubscription<K>> {
        self.typed::<signals_calls::Subscribe, _>(&|f| write!(f, "{sig}"), || self.subscribed(sig))
    }

    #[track_caller]
    fn recv(&self, sub: &LibcSubscription<K>) -> io::Result<Option<NonZeroU32>> {
        self.typed::<signals_calls::Recv, _>(&|f| write!(f, "{sub:?}"), || self.received(sub))
    }

    #[track_caller]
    fn recv_by(&self, sub: &LibcSubscription<K>, deadline: Timestamp) -> io::Result<Option<NonZeroU32>> {
        self.typed::<signals_calls::RecvBy, _>(&|f| write!(f, "{sub:?} by {deadline}"), || {
            let fd = sub.eventfd()?;
            self.os.look_until(fd, libc::POLLIN, deadline, || self.received(sub))
        })
    }

    #[track_caller]
    fn disposition(&self, sig: Signal) -> io::Result<Disposition> {
        self.typed::<signals_calls::Disposition, _>(&|f| write!(f, "{sig}"), || {
            named(sig)?;
            Ok(match self.current(sig)?.handler {
                SigHandler::Default => Disposition::Default,
                SigHandler::Ignore => Disposition::Ignore,
                SigHandler::Action(f) if handler::is_ours(f) => Disposition::Subscribed,
                SigHandler::Handler(_) | SigHandler::Action(_) => Disposition::Handled,
            })
        })
    }

    #[track_caller]
    fn ignore(&self, sig: Signal) -> io::Result<()> {
        self.typed::<signals_calls::Ignore, _>(&|f| write!(f, "{sig}"), || {
            catchable(sig)?;
            not_subscribed(&self.current(sig)?)?;
            // SAFETY: `SIG_IGN` runs no handler.
            unsafe { self.kernel().sigaction(sig, Some(SigAction::new(SigHandler::Ignore))) }.map(drop)
        })
    }

    #[track_caller]
    fn kill(&self, pid: Pid, sig: Signal) -> io::Result<()> {
        self.typed::<signals_calls::Kill, _>(&|f| write!(f, "{pid:?} {sig}"), || {
            sendable(sig)?;
            self.kernel().kill(pid, sig)
        })
    }

    #[track_caller]
    fn killpg(&self, pgid: Pgid, sig: Signal) -> io::Result<()> {
        self.typed::<signals_calls::Killpg, _>(&|f| write!(f, "{pgid:?} {sig}"), || {
            sendable(sig)?;
            self.kernel().killpg(pgid, sig)
        })
    }

    #[track_caller]
    fn pidfd_send_signal(&self, target: &(impl AsPidfd<Self> + ?Sized), sig: Signal) -> io::Result<()> {
        let fd = target.as_descriptor();
        self.typed::<signals_calls::PidfdSendSignal, _>(&|f| write!(f, "{fd} {sig}"), || {
            sendable(sig)?;
            self.kernel().pidfd_send_signal(fd.fd()?, sig)
        })
    }

    #[track_caller]
    fn tgkill(&self, tid: Tid, sig: Signal) -> io::Result<()> {
        self.typed::<signals_calls::Tgkill, _>(&|f| write!(f, "{tid:?} {sig}"), || {
            sendable(sig)?;
            let k = self.kernel();
            k.tgkill(k.getpid(), tid, sig)
        })
    }

    #[track_caller]
    fn raise(&self, sig: Signal) -> io::Result<()> {
        self.typed::<signals_calls::Raise, _>(&|f| write!(f, "{sig}"), || {
            sendable(sig)?;
            let k = self.kernel();
            k.tgkill(k.getpid(), k.gettid(), sig)
        })
    }

    #[track_caller]
    fn pthread_sigmask(&self, how: MaskHow, set: SignalSet) -> io::Result<SignalSet> {
        self.typed::<signals_calls::PthreadSigmask, _>(&|f| write!(f, "{how:?} {set:?}"), || self.kernel().pthread_sigmask(how, set))
    }

    #[track_caller]
    unsafe fn sigaction(&self, sig: Signal, action: SigAction) -> io::Result<SigAction> {
        self.typed::<signals_calls::Sigaction, _>(&|f| write!(f, "{sig} {:?}", action.handler), || {
            catchable(sig)?;
            not_subscribed(&self.current(sig)?)?;
            // SAFETY: the caller upholds this method's `# Safety`, the row's.
            unsafe { self.kernel().sigaction(sig, Some(action)) }
        })
    }

    #[track_caller]
    unsafe fn sigaltstack(&self, stack: Option<AltStack<'_>>) -> io::Result<()> {
        let detail = if stack.is_some() { "a stack" } else { "none" };
        self.typed::<signals_calls::Sigaltstack, _>(&|f| f.write_str(detail), || {
            // SAFETY: the caller upholds this method's `# Safety`, the row's.
            unsafe { self.kernel().sigaltstack(stack) }
        })
    }
}
