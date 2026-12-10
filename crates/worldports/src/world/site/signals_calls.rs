//! The signals part's call markers and labelled views.

use core::num::NonZeroU32;
use std::io;

use super::{At, Call, World};
use crate::{
    Timestamp,
    world::{AltStack, AsPidfd, Disposition, MaskHow, Pgid, Pid, SigAction, Signal, SignalSet, Signals, Tid},
};

calls! { Signals = Signals.signals, signals:
    Subscribe = "signals.subscribe" => fn subscribe(sig: Signal) -> io::Result<P::Subscription>;
    Recv = "signals.recv" => fn recv(sub: &P::Subscription) -> io::Result<Option<NonZeroU32>>;
    RecvBy = "signals.recv_by" => fn recv_by(sub: &P::Subscription, deadline: Timestamp) -> io::Result<Option<NonZeroU32>>;
    Disposition = "signals.disposition" => fn disposition(sig: Signal) -> io::Result<Disposition>;
    Ignore = "signals.ignore" => fn ignore(sig: Signal) -> io::Result<()>;
    Kill = "signals.kill" => fn kill(pid: Pid, sig: Signal) -> io::Result<()>;
    Killpg = "signals.killpg" => fn killpg(pgid: Pgid, sig: Signal) -> io::Result<()>;
    PidfdSendSignal = "signals.pidfd_send_signal" => fn pidfd_send_signal(target: &(impl AsPidfd<P> + ?Sized), sig: Signal) -> io::Result<()>;
    Tgkill = "signals.tgkill" => fn tgkill(tid: Tid, sig: Signal) -> io::Result<()>;
    Raise = "signals.raise" => fn raise(sig: Signal) -> io::Result<()>;
    PthreadSigmask = "signals.pthread_sigmask" => fn pthread_sigmask(how: MaskHow, set: SignalSet) -> io::Result<SignalSet>;
    ; unsafe:
    Sigaction = "signals.sigaction" => fn sigaction(sig: Signal, action: SigAction) -> io::Result<SigAction>;
    Sigaltstack = "signals.sigaltstack" => fn sigaltstack(stack: Option<AltStack<'_>>) -> io::Result<()>;
}
