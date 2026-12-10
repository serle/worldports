//! `NoSignals`: the stand-in for a world that neither catches nor sends signals.

use core::num::NonZeroU32;
use std::io;

use super::{AltStack, Disposition, MaskHow, SigAction, SignalSet, Signals};
use crate::{
    Timestamp,
    world::{AsPidfd, Descriptors, LibraryFd, Never, Pgid, Pid, Scheduled, Signal, Threads, Tid, unsupported},
};

/// The signals of a world that has none: every call answers `Unsupported`, and its
/// subscription is [`Never`].
///
/// ```
/// use worldports::{NoSignals, Signal, Signals};
///
/// let refused = NoSignals.subscribe(Signal::TERM).unwrap_err();
/// assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct NoSignals;

impl Descriptors for NoSignals {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

impl<T: Threads> Scheduled<T> for NoSignals {}

impl Signals for NoSignals {
    type Subscription = Never;

    fn subscribe(&self, _sig: Signal) -> io::Result<Never> {
        Err(unsupported())
    }

    fn recv(&self, sub: &Never) -> io::Result<Option<NonZeroU32>> {
        sub.absurd()
    }

    fn recv_by(&self, sub: &Never, _deadline: Timestamp) -> io::Result<Option<NonZeroU32>> {
        sub.absurd()
    }

    fn disposition(&self, _sig: Signal) -> io::Result<Disposition> {
        Err(unsupported())
    }

    fn ignore(&self, _sig: Signal) -> io::Result<()> {
        Err(unsupported())
    }

    fn kill(&self, _pid: Pid, _sig: Signal) -> io::Result<()> {
        Err(unsupported())
    }

    fn killpg(&self, _pgid: Pgid, _sig: Signal) -> io::Result<()> {
        Err(unsupported())
    }

    fn pidfd_send_signal(&self, _target: &(impl AsPidfd<Self> + ?Sized), _sig: Signal) -> io::Result<()> {
        Err(unsupported())
    }

    fn tgkill(&self, _tid: Tid, _sig: Signal) -> io::Result<()> {
        Err(unsupported())
    }

    fn raise(&self, _sig: Signal) -> io::Result<()> {
        Err(unsupported())
    }

    fn pthread_sigmask(&self, _how: MaskHow, _set: SignalSet) -> io::Result<SignalSet> {
        Err(unsupported())
    }

    #[expect(unsafe_code, reason = "the trait's contract; the stand-in refuses, so it relies on nothing")]
    unsafe fn sigaction(&self, _sig: Signal, _action: SigAction) -> io::Result<SigAction> {
        Err(unsupported())
    }

    #[expect(unsafe_code, reason = "the trait's contract; the stand-in refuses, so it relies on nothing")]
    unsafe fn sigaltstack(&self, _stack: Option<AltStack<'_>>) -> io::Result<()> {
        Err(unsupported())
    }
}
