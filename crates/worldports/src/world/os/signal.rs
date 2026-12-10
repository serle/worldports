//! `Signal`: a signal's number, its name (`TERM`), and the name read back.

use core::{fmt, str::FromStr};

use thiserror::Error;

/// A signal (`signal(7)`'s numbers), shown by its name without the `SIG` prefix (`TERM`).
///
/// ```
/// use worldports::Signal;
///
/// assert_eq!("TERM".parse(), Ok(Signal::TERM));
/// assert_eq!("SIGHUP".parse(), Ok(Signal::HUP));
/// assert_eq!(Signal::from_raw(36).to_string(), "RTMIN+2");
/// assert!("TERMINATE".parse::<Signal>().is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Signal(i32);

/// Writes the named signals' constants and their names from one list.
macro_rules! named {
    ($($(#[$doc:meta])* $name:ident = $n:literal,)*) => {
        impl Signal {
            $($(#[$doc])* pub const $name: Self = Self($n);)*

            /// Returns its name without `SIG` (`TERM`), for the standard signals 1 to 31.
            #[must_use]
            pub const fn name(self) -> Option<&'static str> {
                match self.0 {
                    $($n => Some(stringify!($name)),)*
                    _ => None,
                }
            }

            /// The standard signals, by name.
            const NAMED: &[(&str, Self)] = &[$((stringify!($name), Self::$name)),*];
        }
    };
}

named! {
    /// `SIGHUP`: the terminal hung up, or a daemon is asked to reload.
    HUP = 1,
    /// `SIGINT`: an interrupt from the keyboard.
    INT = 2,
    /// `SIGQUIT`: a quit from the keyboard, with a core dump.
    QUIT = 3,
    /// `SIGILL`: an illegal instruction.
    ILL = 4,
    /// `SIGTRAP`: a breakpoint.
    TRAP = 5,
    /// `SIGABRT`: `abort(3)`.
    ABRT = 6,
    /// `SIGBUS`: a bad memory access (a mapping past its file's end).
    BUS = 7,
    /// `SIGFPE`: an arithmetic fault.
    FPE = 8,
    /// `SIGKILL`: cannot be caught, blocked or ignored.
    KILL = 9,
    /// `SIGUSR1`.
    USR1 = 10,
    /// `SIGSEGV`: an invalid memory reference.
    SEGV = 11,
    /// `SIGUSR2`.
    USR2 = 12,
    /// `SIGPIPE`: a write to a pipe with no reader.
    PIPE = 13,
    /// `SIGALRM`: a timer.
    ALRM = 14,
    /// `SIGTERM`: a request to end.
    TERM = 15,
    /// `SIGSTKFLT`.
    STKFLT = 16,
    /// `SIGCHLD`: a child stopped or ended.
    CHLD = 17,
    /// `SIGCONT`: continue a stopped process.
    CONT = 18,
    /// `SIGSTOP`: stop the process; cannot be caught, blocked or ignored.
    STOP = 19,
    /// `SIGTSTP`: a stop from the terminal.
    TSTP = 20,
    /// `SIGTTIN`: a background read from the terminal.
    TTIN = 21,
    /// `SIGTTOU`: a background write to the terminal.
    TTOU = 22,
    /// `SIGURG`: urgent data on a socket.
    URG = 23,
    /// `SIGXCPU`: the CPU time limit passed.
    XCPU = 24,
    /// `SIGXFSZ`: the file size limit passed.
    XFSZ = 25,
    /// `SIGVTALRM`: a virtual timer.
    VTALRM = 26,
    /// `SIGPROF`: a profiling timer.
    PROF = 27,
    /// `SIGWINCH`: the terminal's window changed size.
    WINCH = 28,
    /// `SIGIO`: I/O is possible on a descriptor.
    IO = 29,
    /// `SIGPWR`: a power failure.
    PWR = 30,
    /// `SIGSYS`: a bad system call.
    SYS = 31,
}

impl Signal {
    /// Signals 0: no signal, only the checks (`kill(pid, 0)`).
    pub const NONE: Self = Self(0);
    /// The first real-time signal a program may use: glibc's `SIGRTMIN`, after the two the C
    /// library keeps for its threads, as `kill -l` numbers them. 32 and 33 show as numbers.
    const RTMIN: i32 = 34;
    /// The last signal number.
    const MAX: i32 = 64;

    /// Returns the signal numbered `n`.
    #[must_use]
    pub const fn from_raw(n: i32) -> Self {
        Self(n)
    }
    /// Returns its number.
    #[must_use]
    pub const fn raw(self) -> i32 {
        self.0
    }
    /// Checks whether it stops a process (`SIGSTOP`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`).
    #[must_use]
    pub const fn stops(self) -> bool {
        matches!(self.0, 19..=22)
    }
}

/// The name without `SIG` (`TERM`); a real-time signal as `RTMIN+n`; any other number as itself.
impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None if (Self::RTMIN..=Self::MAX).contains(&self.0) => write!(f, "RTMIN+{}", self.0 - Self::RTMIN),
            None => write!(f, "{}", self.0),
        }
    }
}

/// A text that names no signal.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("`{0}` is not a signal: a name such as TERM or SIGTERM, RTMIN+n, or a number from 1 to 64")]
pub struct UnknownSignal(String);

/// Reads a name with or without `SIG` (`TERM`, `SIGTERM`), `RTMIN+n`, or a number from 1 to 64.
impl FromStr for Signal {
    type Err = UnknownSignal;

    fn from_str(s: &str) -> Result<Self, UnknownSignal> {
        let bare = s.strip_prefix("SIG").unwrap_or(s);
        let n = if let Some(&(_, signal)) = Self::NAMED.iter().find(|(name, _)| *name == bare) {
            signal.0
        } else if let Some(offset) = bare.strip_prefix("RTMIN+") {
            offset.parse::<i32>().ok().and_then(|o| Self::RTMIN.checked_add(o)).unwrap_or(0)
        } else {
            bare.parse().unwrap_or(0)
        };
        if (1..=Self::MAX).contains(&n) { Ok(Self(n)) } else { Err(UnknownSignal(s.to_owned())) }
    }
}
