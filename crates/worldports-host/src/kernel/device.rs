//! `DeviceLinux`: the running kernel on a device's own processor, whose floor is the device's.

use std::io;

use super::{Kernel, RawCall, SiteObserver};
use worldports::{BelowFloor, DeviceFloor, KernelFeature, KernelVersion, Reach};

/// [`Linux`](super::Linux) on a device's floor: every call is the system call itself, and
/// [`Kernel::floor`] answers the device's, so the calls above it answer `Unsupported` carrying
/// [`BelowFloor`] or take their stated fallback.
///
/// A device and a host of one architecture are one Rust target, so the floor travels in this
/// value, which [`Host::checked_on`](crate::Host::checked_on) builds after checking the running
/// kernel against it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceLinux {
    floor: DeviceFloor,
}

impl DeviceLinux {
    /// Returns the kernel on `floor`, without checking the running kernel against it:
    /// [`Host::checked_on`](crate::Host::checked_on) checks.
    #[must_use]
    pub const fn on(floor: DeviceFloor) -> Self {
        Self { floor }
    }
}

impl SiteObserver for DeviceLinux {}

// SAFETY: every method is the system call it is named after, as `Linux`'s; only the floor differs.
unsafe impl Kernel for DeviceLinux {
    const REACH: Reach = Reach::REAL;
    #[inline(always)]
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    #[inline(always)]
    fn floor(&self) -> KernelVersion {
        self.floor.version
    }
}

/// Answers whether `kernel` has `feature`: `Ok` on its floor or above, and `Unsupported` carrying
/// [`BelowFloor`] otherwise. On [`Linux`](super::Linux) the compare folds away.
#[inline(always)]
pub(crate) fn has<K: Kernel>(kernel: &K, feature: KernelFeature) -> io::Result<()> {
    let floor = kernel.floor();
    if floor >= feature.since() { Ok(()) } else { Err(BelowFloor { feature, floor }.into()) }
}
