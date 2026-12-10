//! The values of a memory-sharing helper: `clone(2)` with `CLONE_VM`, and the `__WALL` wait that
//! reaps it.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{fmt, num::NonZeroI32};

use super::Signal;
use crate::world::flags::flag_set;

flag_set! {
    /// What a `clone_vm` helper shares besides the memory, and the signal its exit sends.
    ///
    /// `clone(2)`'s flags, with `CLONE_VM` always set; the exit signal is
    /// [`CloneVm::with_exit_signal`]'s. `CloneVm::default()` shares nothing more and sends no
    /// signal.
    #[derive(Default)]
    CloneVm(u64) {
        /// The caller's thread is suspended until the helper exits (`CLONE_VFORK`).
        VFORK = 0x4000;
        /// The helper shares the descriptor table (`CLONE_FILES`).
        FILES = 0x400;
        /// The helper shares the root, working directory and umask (`CLONE_FS`).
        FS = 0x200;
    }
}

impl CloneVm {
    /// The bits a helper's flags may hold: the three above and an exit signal (`CSIGNAL`).
    pub const ALLOWED: u64 = Self::VFORK.bits() | Self::FILES.bits() | Self::FS.bits() | 0xff;

    /// Returns these flags with the helper's exit sending `signal` to the parent; with none (the
    /// default), only a wait with `__WALL` or `__WCLONE` sees the helper.
    #[must_use]
    pub const fn with_exit_signal(self, signal: Signal) -> Self {
        Self::from_bits_retain((self.bits() & !0xff) | (signal.raw().cast_unsigned() as u64 & 0xff))
    }
}

/// A `clone_vm` helper's process id: waited for once, by [`Os::waitpid_wall`](super::Os::waitpid_wall),
/// which takes it.
///
/// It is not a [`Pid`](super::Pid) and converts to none: the helper shares the caller's memory
/// and is no participant, so no call that names a process takes it.
#[must_use = "a helper not waited for stays a zombie until the process exits"]
#[derive(PartialEq, Eq, Hash)]
pub struct ClonedPid(NonZeroI32);

impl ClonedPid {
    /// Returns the id of helper `pid`; a world makes it in `clone_vm`.
    pub const fn new(pid: NonZeroI32) -> Self {
        Self(pid)
    }
    /// Returns the helper's process id.
    #[must_use]
    pub const fn raw(&self) -> i32 {
        self.0.get()
    }
}

impl fmt::Debug for ClonedPid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClonedPid({})", self.0)
    }
}

/// How a `clone_vm` helper ended, as `waitpid_wall` answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ClonedExit {
    /// The helper's body returned, or it called `_exit`, with this status (`WEXITSTATUS`).
    Exited(i32),
    /// A signal ended it (`WTERMSIG`): a `SIGBUS` past a huge-page grant, say.
    Signalled(Signal),
}

#[cfg(test)]
mod tests {
    use super::CloneVm;
    use crate::world::Signal;

    /// The exit signal takes the low byte (`CSIGNAL`), replacing any earlier one, and leaves the
    /// sharing flags alone; every flag a helper may hold is in `ALLOWED`.
    #[test]
    fn the_exit_signal_is_the_low_byte() {
        let f = CloneVm::FILES.with_exit_signal(Signal::CHLD).with_exit_signal(Signal::USR1);
        assert_eq!(f.bits(), CloneVm::FILES.bits() | 10);
        assert_eq!(f.bits() & !CloneVm::ALLOWED, 0);
        assert_eq!(CloneVm::default().bits(), 0);
    }
}
