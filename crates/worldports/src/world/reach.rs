//! Whether a world's storage reaches a real device: `Reach`, a claim of "simulated" bound to the
//! type that makes it, and `reaches_real_device`, the read.

use core::any::TypeId;

use super::{Fs, World};

/// Whether the calls made through a part reach a real device's cache: [`Reach::REAL`], or a
/// claim of "simulated" made by one type.
///
/// A claim is bound to the type that makes it, so a part that returns another part's claim in
/// safe code answers real, the safe direction: a wrong "real" couples a world to the machine's
/// state, while a wrong "simulated" would open a second gate over one device.
///
/// ```
/// use worldports::Reach;
///
/// /// A disk that lives in memory.
/// struct SimDisk;
/// // SAFETY: no call made through `SimDisk` leaves the process's memory.
/// const SIM: Reach = unsafe { Reach::simulated_by::<SimDisk>() };
///
/// assert!(SIM.is_simulated_by::<SimDisk>());
/// assert!(!SIM.is_simulated_by::<u8>(), "a claim names one type");
/// assert!(!Reach::REAL.is_simulated_by::<SimDisk>());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Reach {
    /// The type that claims "simulated", or `None` for real.
    claim: Option<TypeId>,
}

impl Reach {
    /// The calls reach the real machine's devices.
    pub const REAL: Self = Self { claim: None };

    /// Returns the claim, made by `P`, that the calls made through it reach no real device.
    ///
    /// # Safety
    ///
    /// No call made through `P` reaches a real device's cache: each is answered from memory or
    /// refused.
    #[expect(unsafe_code, reason = "a promise the compiler cannot check: the `# Safety` section states it")]
    #[must_use]
    pub const unsafe fn simulated_by<P: ?Sized + 'static>() -> Self {
        Self { claim: Some(TypeId::of::<P>()) }
    }

    /// Returns whether this is the claim of "simulated" that `P` made.
    #[must_use]
    pub fn is_simulated_by<P: ?Sized + 'static>(self) -> bool {
        self.claim == Some(TypeId::of::<P>())
    }
}

/// Returns whether `w`'s storage reaches a real device: true unless its files part answers a
/// claim of "simulated" made by its own type.
///
/// A library whose value is a fact of a real device (a write-back gate over one drive) keeps it
/// in a process static when this is true, so every world over the machine's storage shares it,
/// and in the world's own cells otherwise.
#[must_use]
pub fn reaches_real_device<W: World>(w: &W) -> bool {
    !w.fs().reach().is_simulated_by::<W::Fs>()
}

#[cfg(test)]
mod tests {
    use super::Reach;

    struct Disk;

    #[test]
    #[expect(unsafe_code, reason = "a claim is made in an `unsafe` block")]
    fn a_claim_names_its_type_and_real_names_none() {
        // SAFETY: a test claim; nothing is called through `Disk`.
        let sim = unsafe { Reach::simulated_by::<Disk>() };
        assert!(sim.is_simulated_by::<Disk>());
        assert!(!sim.is_simulated_by::<u8>());
        assert!(!Reach::REAL.is_simulated_by::<Disk>());
        assert_ne!(sim, Reach::REAL);
    }
}
