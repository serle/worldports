//! The signals part: subscribing to a signal as a descriptor a wait can hold, and sending signals
//! to a child, a process, a process group or one of the program's own threads.

mod none;
mod values;

use core::num::NonZeroU32;
use std::io;

pub use self::none::NoSignals;
pub use self::values::{AltStack, Disposition, MaskHow, SigAction, SigActionFlags, SigHandler, SignalSet};
use super::{AsDescriptor, AsPidfd, Descriptors, Leak, Pgid, Pid, Signal, Tid};
use crate::Timestamp;

/// Signals: learning that one arrived, through a subscription a poller can hold, and sending
/// them.
///
/// Subscribing to a signal takes it over: it no longer ends the program, and the subscription
/// becomes readable each time it arrives. Every subscription to a signal sees every delivery,
/// and standard signals coalesce, so [`recv`](Self::recv) answers how many deliveries arrived
/// since the last take, at least one: "at least once", never "once per send". Once subscribed
/// to, a signal stays caught for the rest of the process; with no subscription it is dropped.
///
/// The handles are inert: a `Subscription` has no methods of its own. The receives follow the
/// contract's rule: `recv` never waits and answers `Ok(None)` when nothing has arrived;
/// `recv_by(.., deadline)` waits until `recv` would answer something, or until the deadline.
///
/// ```no_run
/// use std::time::Duration;
///
/// use worldports::{Signal, Signals, prelude::*};
///
/// /// Waits up to a second for the operator's `SIGTERM` before the SPX book is flushed.
/// fn stop_requested<W: World>(w: &W) -> std::io::Result<bool> {
///     let term = w.signals().subscribe(Signal::TERM)?;
///     let deadline = w.clock().now() + Duration::from_secs(1);
///     Ok(w.signals().recv_by(&term, deadline)?.is_some())
/// }
/// ```
///
/// A subscription is not a process, so it cannot be signalled:
///
/// ```compile_fail,E0277
/// use worldports::{Signal, Signals, prelude::*};
///
/// fn wrong<W: World>(w: &W) -> std::io::Result<()> {
///     let term = w.signals().subscribe(Signal::TERM)?;
///     w.signals().pidfd_send_signal(&term, Signal::TERM)
/// }
/// ```
///
/// # Implementing it
///
/// Every call is required. [`NoSignals`] is the stand-in.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a signals part: it does not implement `Signals`", label = "a signals part subscribes to signals and sends them")]
pub trait Signals: Descriptors + Clone + Send + Sync + Sized {
    /// A subscription to one signal: readable while a delivery waits to be taken. In a forked
    /// child, an inherited one answers `Forked`, and its drop does nothing.
    type Subscription: AsDescriptor<Self> + Leak + Send + Sync + 'static;

    /// Subscribes to `sig`: from now on it no longer takes its default action, and the
    /// subscription is readable each time it arrives. A signal inherited as ignored is taken
    /// over; a program that honours `nohup` reads [`disposition`](Self::disposition) first.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for `KILL`, `STOP`, a fault signal (`SEGV`, `BUS`, `FPE`, `ILL`) and a
    /// number the C library keeps; `AlreadyExists` when a handler not of this world owns the
    /// signal; `QuotaExceeded` when every subscription slot is taken; `Unsupported` where the
    /// world cannot catch signals.
    fn subscribe(&self, sig: Signal) -> io::Result<Self::Subscription>;

    /// Takes the deliveries `sub` has seen since its last take: how many, at least one, or
    /// `Ok(None)` when none has arrived. The subscription is not readable after it, until the
    /// next delivery.
    ///
    /// # Errors
    ///
    /// `Forked` (as the error's payload) in a forked child.
    fn recv(&self, sub: &Self::Subscription) -> io::Result<Option<NonZeroU32>>;

    /// Waits for a delivery to `sub` until `deadline` on the world's clock, and answers as
    /// [`recv`](Self::recv) does: `Ok(None)` at the deadline.
    ///
    /// # Errors
    ///
    /// As [`recv`](Self::recv); `Unsupported` where the world cannot wait.
    fn recv_by(&self, sub: &Self::Subscription, deadline: Timestamp) -> io::Result<Option<NonZeroU32>>;

    /// Returns what happens to `sig` when it arrives.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a number that names no signal, or one the C library keeps.
    fn disposition(&self, sig: Signal) -> io::Result<Disposition>;

    /// Ignores `sig` from now on (`SIG_IGN`). The check for a subscription and the install are
    /// two steps: a [`subscribe`](Self::subscribe) of `sig` on another thread between them is
    /// overwritten, and its subscription is never woken. A program sets its own actions before
    /// it subscribes to the same signals, or from the thread that subscribes.
    ///
    /// # Errors
    ///
    /// `AlreadyExists` for a signal this world has subscribed to, whose handler stays; a
    /// program that wants it ignored drops its subscriptions. `InvalidInput` for `KILL`, `STOP`
    /// and a number the C library keeps.
    fn ignore(&self, sig: Signal) -> io::Result<()>;

    /// Sends `sig` to process `pid` (`kill(2)`). Signalling a child by its number races with
    /// the number's reuse: a child is signalled with [`pidfd_send_signal`](Self::pidfd_send_signal).
    ///
    /// # Errors
    ///
    /// As `kill(2)`: `ESRCH` (its raw error) for no such process, `PermissionDenied`;
    /// `InvalidInput` for 32 and 33, which the C library keeps.
    fn kill(&self, pid: Pid, sig: Signal) -> io::Result<()>;

    /// Sends `sig` to every process of group `pgid` (`killpg(3)`).
    ///
    /// # Errors
    ///
    /// As `killpg(3)`; `InvalidInput` for 32 and 33, which the C library keeps.
    fn killpg(&self, pgid: Pgid, sig: Signal) -> io::Result<()>;

    /// Sends `sig` to the process `target` names: a child, or a pidfd (`pidfd_send_signal(2)`).
    ///
    /// # Errors
    ///
    /// As `pidfd_send_signal(2)`: `ESRCH` (its raw error) once the process has ended;
    /// `InvalidInput` for 32 and 33, which the C library keeps.
    fn pidfd_send_signal(&self, target: &(impl AsPidfd<Self> + ?Sized), sig: Signal) -> io::Result<()>;

    /// Sends `sig` to thread `tid` of this process (`tgkill(2)`).
    ///
    /// # Errors
    ///
    /// As `tgkill(2)`: `ESRCH` (its raw error) for no such thread of this process; `InvalidInput`
    /// for 32 and 33, which the C library keeps.
    fn tgkill(&self, tid: Tid, sig: Signal) -> io::Result<()>;

    /// Sends `sig` to the calling thread.
    ///
    /// # Errors
    ///
    /// As `tgkill(2)`; `InvalidInput` for 32 and 33, which the C library keeps.
    fn raise(&self, sig: Signal) -> io::Result<()>;

    /// Changes the calling thread's signal mask as `how` says, and answers the mask before.
    /// The two signals the C library keeps are never blocked.
    ///
    /// # Errors
    ///
    /// As `pthread_sigmask(3)`.
    fn pthread_sigmask(&self, how: MaskHow, set: SignalSet) -> io::Result<SignalSet>;

    /// Installs `action` for `sig`, and answers the action before: for a program that needs a
    /// handler of its own. As with [`ignore`](Self::ignore), a [`subscribe`](Self::subscribe)
    /// of `sig` racing it on another thread can be overwritten and never woken.
    ///
    /// # Safety
    ///
    /// The handler runs at any instruction of any thread: it uses only async-signal-safe
    /// operations (no allocation, no lock, no unwinding), saves and restores `errno`, and stays
    /// sound for as long as it is installed. With [`SigActionFlags::ONSTACK`], the thread's
    /// alternate stack is live while the handler may run.
    ///
    /// # Errors
    ///
    /// `AlreadyExists` for a signal this world has subscribed to; `InvalidInput` for `KILL`,
    /// `STOP` and a number the C library keeps; as `sigaction(2)`.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn sigaction(&self, sig: Signal, action: SigAction) -> io::Result<SigAction>;

    /// Sets the calling thread's alternate signal stack, or with `None` disables it.
    ///
    /// # Safety
    ///
    /// The stack stays live, and is used for nothing else, until it is replaced or disabled, or
    /// the thread ends: a handler installed with [`SigActionFlags::ONSTACK`] may run on it at
    /// any instruction.
    ///
    /// # Errors
    ///
    /// As `sigaltstack(2)`: `ENOMEM` for a stack below `MINSIGSTKSZ`, `EPERM` while a handler
    /// runs on the current one.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn sigaltstack(&self, stack: Option<AltStack<'_>>) -> io::Result<()>;
}
