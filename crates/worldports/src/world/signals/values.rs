//! The values `Signals` takes and answers: a set of signals, how a mask changes, a signal's
//! disposition, a program's own action, and an alternate stack.

use core::{ffi::c_void, fmt};

use crate::world::{Signal, flags::flag_set};

/// A set of signals 1 to 64, as a thread's mask holds them: bit `n - 1` for signal `n`.
///
/// ```
/// use worldports::{Signal, SignalSet};
///
/// let set = SignalSet::EMPTY.with(Signal::TERM).with(Signal::HUP);
/// assert!(set.contains(Signal::TERM));
/// assert!(!set.contains(Signal::INT));
/// assert_eq!(set.iter().collect::<Vec<_>>(), [Signal::HUP, Signal::TERM]);
/// ```
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SignalSet(u64);

impl SignalSet {
    /// No signal.
    pub const EMPTY: Self = Self(0);
    /// Every signal, 1 to 64.
    pub const FULL: Self = Self(u64::MAX);

    /// Returns the bit of `sig`: none for a number outside 1 to 64.
    const fn bit(sig: Signal) -> u64 {
        match sig.raw() {
            n @ 1..=64 => 1 << (n - 1),
            _ => 0,
        }
    }

    /// Returns this set with `sig` added; a number outside 1 to 64 adds nothing.
    #[must_use]
    pub const fn with(self, sig: Signal) -> Self {
        Self(self.0 | Self::bit(sig))
    }

    /// Returns this set with `sig` taken out.
    #[must_use]
    pub const fn without(self, sig: Signal) -> Self {
        Self(self.0 & !Self::bit(sig))
    }

    /// Returns whether `sig` is in the set.
    #[must_use]
    pub const fn contains(self, sig: Signal) -> bool {
        let bit = Self::bit(sig);
        bit != 0 && self.0 & bit != 0
    }

    /// Returns whether the set holds no signal.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the set as its 64 bits, bit `n - 1` for signal `n`: the kernel's `sigset_t` word.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Returns the set whose bit `n - 1` is set for each signal `n` it holds.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Returns the signals in the set, lowest number first.
    pub fn iter(self) -> impl Iterator<Item = Signal> {
        (1..=64).filter(move |&n| self.0 & (1 << (n - 1)) != 0).map(Signal::from_raw)
    }
}

impl FromIterator<Signal> for SignalSet {
    fn from_iter<I: IntoIterator<Item = Signal>>(signals: I) -> Self {
        signals.into_iter().fold(Self::EMPTY, Self::with)
    }
}

/// The signals by name: `{HUP, TERM}`.
impl fmt::Debug for SignalSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter().map(|s| fmt::from_fn(move |f| fmt::Display::fmt(&s, f)))).finish()
    }
}

/// How [`Signals::pthread_sigmask`](super::Signals::pthread_sigmask) changes the calling
/// thread's mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaskHow {
    /// Adds the set's signals to the mask (`SIG_BLOCK`).
    Block,
    /// Takes the set's signals out of the mask (`SIG_UNBLOCK`).
    Unblock,
    /// Makes the set the mask (`SIG_SETMASK`).
    Set,
}

/// What happens to a signal when it arrives, as [`Signals::disposition`](super::Signals::disposition)
/// reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Disposition {
    /// Its default action: for most signals, the process ends.
    Default,
    /// It is ignored (`SIG_IGN`), perhaps since the program was started under `nohup`.
    Ignore,
    /// The world's subscriptions catch it; with none, it is dropped.
    Subscribed,
    /// A handler of the program's own, or a library's, catches it.
    Handled,
}

/// A program's own handler, as `sigaction(2)` installs it. Not comparable: two function
/// pointers to one function may differ, and two to different functions may be equal.
#[derive(Clone, Copy, Debug)]
pub enum SigHandler {
    /// The signal's default action (`SIG_DFL`).
    Default,
    /// The signal is ignored (`SIG_IGN`).
    Ignore,
    /// A function of the signal's number (`sa_handler`).
    Handler(extern "C" fn(i32)),
    /// A function of the number, its `siginfo_t` and its `ucontext_t` (`sa_sigaction`, with
    /// `SA_SIGINFO`).
    Action(extern "C" fn(i32, *mut c_void, *mut c_void)),
}

flag_set! {
    /// The flags of a [`SigAction`] (`sa_flags`), Linux's values. `SA_SIGINFO` is not among them:
    /// [`SigHandler::Action`] sets it.
    #[derive(Default)]
    SigActionFlags(u32) {
        /// No `SIGCHLD` when a child stops or continues (`SA_NOCLDSTOP`).
        NOCLDSTOP = 0x1;
        /// Children that end are not kept for a wait (`SA_NOCLDWAIT`).
        NOCLDWAIT = 0x2;
        /// The handler runs on the alternate stack (`SA_ONSTACK`).
        ONSTACK = 0x0800_0000;
        /// A system call the signal interrupts restarts (`SA_RESTART`).
        RESTART = 0x1000_0000;
        /// The signal is not blocked while its handler runs (`SA_NODEFER`).
        NODEFER = 0x4000_0000;
        /// The action returns to the default once the handler starts (`SA_RESETHAND`).
        RESETHAND = 0x8000_0000_u32;
    }
}

/// A signal's action: what [`Signals::sigaction`](super::Signals::sigaction) installs and
/// answers.
#[derive(Clone, Copy, Debug)]
pub struct SigAction {
    /// What runs when the signal arrives.
    pub handler: SigHandler,
    /// The signals blocked while the handler runs, beside the signal itself.
    pub mask: SignalSet,
    /// The action's flags.
    pub flags: SigActionFlags,
}

impl SigAction {
    /// Returns the action `handler` with no signal blocked and no flag.
    #[must_use]
    pub const fn new(handler: SigHandler) -> Self {
        Self {
            handler,
            mask: SignalSet::EMPTY,
            flags: SigActionFlags::empty(),
        }
    }
}

/// An alternate signal stack: the run of memory a handler installed with
/// [`SigActionFlags::ONSTACK`] runs on (`sigaltstack(2)`).
#[derive(Debug)]
pub struct AltStack<'a> {
    stack: &'a mut [u8],
}

impl<'a> AltStack<'a> {
    /// Returns the alternate stack over `stack`, which must hold at least the kernel's
    /// `MINSIGSTKSZ`.
    #[must_use]
    pub const fn new(stack: &'a mut [u8]) -> Self {
        Self { stack }
    }

    /// Returns the stack's memory.
    #[must_use]
    pub const fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut *self.stack
    }
}
