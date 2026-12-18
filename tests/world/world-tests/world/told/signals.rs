//! Every call of the signals part, each made once at a site.

use std::time::Duration;

use worldports::{MaskHow, SigAction, SigHandler, Signal, SignalSet, World, conformance::Breach, prelude::*, signals_calls};

use super::{Lines, told};

/// A subscription and its receives, the sends of the null signal to this process by every route,
/// and the mask, the action and the alternate stack each set to what it already is; its answer is
/// the lines the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn signals<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let null = Signal::from_raw(0);

    let sub = told!(lines, w, signals_calls::Subscribe, subscribe(Signal::USR1)).expect("subscribe");
    let _ = told!(lines, w, signals_calls::Raise, raise(Signal::USR1));
    let _ = told!(lines, w, signals_calls::Recv, recv(&sub));
    // Taken above, so this one waits out its deadline.
    let _ = told!(lines, w, signals_calls::RecvBy, recv_by(&sub, soon(w)));
    let _ = told!(lines, w, signals_calls::Disposition, disposition(Signal::USR1));
    // The window's change is ignored by default already.
    let _ = told!(lines, w, signals_calls::Ignore, ignore(Signal::WINCH));

    let os = w.os();
    let _ = told!(lines, w, signals_calls::Kill, kill(os.getpid(), null));
    let _ = told!(lines, w, signals_calls::Killpg, killpg(os.getpgrp(), null));
    let _ = told!(lines, w, signals_calls::Tgkill, tgkill(os.gettid(), null));
    let me = os.pidfd_open(os.getpid()).expect("pidfd_open");
    let _ = told!(lines, w, signals_calls::PidfdSendSignal, pidfd_send_signal(&me, null));

    let _ = told!(lines, w, signals_calls::PthreadSigmask, pthread_sigmask(MaskHow::Block, SignalSet::EMPTY));
    // SAFETY: the default action runs no handler.
    let _ = unsafe { told!(lines, w, signals_calls::Sigaction, sigaction(Signal::URG, SigAction::new(SigHandler::Default))) };
    // SAFETY: no stack is installed, so no handler is left running on one that goes away.
    let _ = unsafe { told!(lines, w, signals_calls::Sigaltstack, sigaltstack(None)) };
    Ok(lines.text())
}
