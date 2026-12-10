//! `Linux`: the running kernel, each method of `Kernel` the system call itself.
//!
//! Design: .notes/design/KERNEL.md

use core::{sync::atomic::AtomicU32, time::Duration};
use std::io;

use worldports::{Clock, PollFd};

use super::{Kernel, SiteObserver};
use crate::{LibcOs, linux::os as raw, os::poll_host};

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
///
/// The waits are not [`Kernel`] calls (a simulator models them in its own `Os`), so they are
/// methods of `Linux` alone: [`futex_wait`](Self::futex_wait), [`futex_wake`](Self::futex_wake)
/// and [`poll`](Self::poll).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Linux;

const _: () = assert!(size_of::<Linux>() == 0, "`Linux` is zero-sized");

impl SiteObserver for Linux {}

// SAFETY: every method is the system call it is named after.
unsafe impl Kernel for Linux {
    #[inline(always)]
    fn for_worker() -> Option<Self> {
        Some(Self)
    }
}

impl Linux {
    /// `futex(FUTEX_WAIT)` on a shared word, waiting at most `timeout` (`None`: no limit).
    ///
    /// # Errors
    ///
    /// As `futex(2)`: `EAGAIN` when the word was not `expected`, `ETIMEDOUT`, `EINTR`.
    #[inline]
    pub fn futex_wait(self, word: &AtomicU32, expected: u32, timeout: Option<Duration>) -> io::Result<()> {
        let ts = timeout.map(timespec);
        raw::futex_wait(word, expected, ts.as_ref())
    }

    /// `futex(FUTEX_WAKE)` of up to `n` waiters on a shared word: the number woken.
    #[inline]
    #[must_use]
    pub fn futex_wake(self, word: &AtomicU32, n: u32) -> u32 {
        raw::futex_wake(word, n)
    }

    /// `ppoll(2)` of `fds`, waiting at most `timeout` (`None`: no limit), each entry's events
    /// filled in: the number of entries with events. A foreign entry reads `NVAL` at once.
    ///
    /// # Errors
    ///
    /// As `ppoll(2)`.
    #[inline]
    pub fn poll<C: Clock, K: Kernel>(self, fds: &mut [PollFd<'_, LibcOs<C, K>>], timeout: Option<Duration>) -> io::Result<usize> {
        poll_host(fds, || timeout.map(timespec))
    }
}

/// A relative timeout as the kernel's `timespec`.
pub(crate) fn timespec(d: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: libc::time_t::try_from(d.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_nsec: libc::c_long::from(d.subsec_nanos().cast_signed()),
    }
}
