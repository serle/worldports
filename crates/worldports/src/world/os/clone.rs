//! The values of a memory-sharing helper: `clone(2)` with `CLONE_VM`, and the `__WALL` wait that
//! reaps it.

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
