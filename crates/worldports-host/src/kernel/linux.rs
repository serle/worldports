//! `Linux`: the running kernel, each method of `Kernel` the system call itself.

use core::time::Duration;

use super::{Kernel, RawCall, SiteObserver};
use worldports::Reach;

/// The running Linux kernel: each method of [`Kernel`] is the system call itself.
///
/// Each method is `#[inline]`, and every hook is empty. Zero-sized; it holds no lock and no static
/// of its own (the default huge page size, read once from `/proc/meminfo`, is the one fact it
/// caches).
///
/// [`Host`](struct@crate::Host) runs on it unless told otherwise, and its methods can be called
/// directly, as a library of typed system calls:
///
/// ```
/// use worldports::{MemfdFlags, StatxMask};
/// use worldports_host::{Kernel, Linux};
///
/// let fd = Linux.memfd_create(c"quotes", MemfdFlags::CLOEXEC)?;
/// Linux.ftruncate(std::os::fd::AsFd::as_fd(&fd), 8192)?;
/// let size = Linux.statx(std::os::fd::AsFd::as_fd(&fd), StatxMask::SIZE)?.size;
/// assert_eq!(size, 8192);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Linux;

const _: () = assert!(size_of::<Linux>() == 0, "`Linux` is zero-sized");

impl SiteObserver for Linux {}

// SAFETY: every method is the system call it is named after.
unsafe impl Kernel for Linux {
    const REACH: Reach = Reach::REAL;
    #[inline(always)]
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    #[inline(always)]
    fn for_worker() -> Option<Self> {
        Some(Self)
    }
}

/// A relative timeout as the kernel's `timespec`.
pub(crate) fn timespec(d: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: libc::time_t::try_from(d.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_nsec: libc::c_long::from(d.subsec_nanos().cast_signed()),
    }
}
