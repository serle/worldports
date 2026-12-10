//! `HostForkGuard`: the fork-detection library's guard, behind the contract's trait.
//!
//! Design: .notes/design/WORLDPORTS.md §05a

use worldports::ForkGuard;

/// `Host`'s fork guard: [`childsafe::ForkGuard`] itself, `#[repr(transparent)]`, four bytes.
///
/// It reads a page the kernel wipes in every child (`MADV_WIPEONFORK`), so it sees any fork,
/// a raw `clone` included, with no handler. The wrapper exists only because the contract's trait
/// cannot be implemented on another crate's type here; it compiles to the guard's own check.
#[derive(Clone, Copy, Debug, Default)]
#[repr(transparent)]
pub struct HostForkGuard(childsafe::ForkGuard);

const _: () = assert!(size_of::<HostForkGuard>() == size_of::<childsafe::ForkGuard>());

impl HostForkGuard {
    /// Returns a guard dated to this process.
    ///
    /// # Panics
    ///
    /// On the first guard made in a process only, when the kernel refuses the page that holds the
    /// process's token (`mmap` or `madvise(MADV_WIPEONFORK)`: out of memory, or the mapping limit
    /// reached).
    #[must_use]
    #[inline]
    pub fn new() -> Self {
        Self(childsafe::ForkGuard::new())
    }

    /// Returns the fork-detection library's guard this one is.
    #[must_use]
    #[inline]
    pub const fn into_inner(self) -> childsafe::ForkGuard {
        self.0
    }
}

impl From<childsafe::ForkGuard> for HostForkGuard {
    #[inline]
    fn from(guard: childsafe::ForkGuard) -> Self {
        Self(guard)
    }
}

impl ForkGuard for HostForkGuard {
    #[inline]
    fn is_forked(&self) -> bool {
        self.0.is_forked()
    }
}
