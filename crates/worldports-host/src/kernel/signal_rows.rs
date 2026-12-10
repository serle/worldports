//! `Kernel`'s rows for signals: the actions, the alternate stack, the mask, and the sends
//! `kill(2)` does not cover.

/// Expands to `Kernel`'s rows for signals.
macro_rules! signal_rows {
    () => {
        /// `sigaction(2)` of `sig`: installs `action` if given (`None` only reads), and answers
        /// the action before.
        ///
        /// # Safety
        ///
        /// As [`Signals::sigaction`](worldports::Signals::sigaction): a handler `action` installs
        /// is sound to run at any instruction of any thread, for as long as it is installed.
        #[inline]
        #[track_caller]
        unsafe fn sigaction(&self, sig: Signal, action: Option<SigAction>) -> io::Result<SigAction> {
            admit!(self, Sigaction);
            // SAFETY: the caller upholds this method's `# Safety`, which is the raw call's.
            unsafe { raw_signal::sigaction(sig, action) }
        }
        /// `sigaltstack(2)` of the calling thread.
        ///
        /// # Safety
        ///
        /// As [`Signals::sigaltstack`](worldports::Signals::sigaltstack): the stack stays live,
        /// and is used for nothing else, while it is installed.
        #[inline]
        #[track_caller]
        unsafe fn sigaltstack(&self, stack: Option<AltStack<'_>>) -> io::Result<()> {
            admit!(self, Sigaltstack);
            // SAFETY: the caller upholds this method's `# Safety`, which is the raw call's.
            unsafe { raw_signal::sigaltstack(stack) }
        }
        /// `pthread_sigmask(3)` of the calling thread: the mask before.
        #[inline]
        #[track_caller]
        fn pthread_sigmask(&self, how: MaskHow, set: SignalSet) -> io::Result<SignalSet> {
            admit!(self, PthreadSigmask);
            raw_signal::pthread_sigmask(how, set)
        }
        /// `killpg(3)`.
        #[inline]
        #[track_caller]
        fn killpg(&self, pgid: Pgid, sig: Signal) -> io::Result<()> {
            admit!(self, Killpg);
            raw_signal::killpg(pgid.as_raw(), sig)
        }
        /// `tgkill(2)` of thread `tid` in process `pid`.
        #[inline]
        #[track_caller]
        fn tgkill(&self, pid: Pid, tid: Tid, sig: Signal) -> io::Result<()> {
            admit!(self, Tgkill);
            raw_signal::tgkill(pid.as_raw(), tid.as_raw(), sig)
        }
    };
}

pub(super) use signal_rows;
