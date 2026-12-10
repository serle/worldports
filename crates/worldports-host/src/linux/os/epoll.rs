//! The poller's calls: `epoll_create1(2)`, `epoll_ctl(2)` and `epoll_pwait2(2)`.

use core::ptr;
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
};

use super::{check, owned};

/// A change to a poller's interest list: the operation of one `epoll_ctl(2)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpollCtl {
    /// Add a descriptor (`EPOLL_CTL_ADD`).
    Add,
    /// Change a descriptor's events and data (`EPOLL_CTL_MOD`).
    Modify,
    /// Remove a descriptor (`EPOLL_CTL_DEL`).
    Delete,
}

/// `epoll_create1(EPOLL_CLOEXEC)`.
pub(crate) fn epoll_create1() -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}

/// `epoll_ctl(2)` of `fd` in poller `epfd`, with `events` and `data` for an add or a modify.
pub(crate) fn epoll_ctl(epfd: BorrowedFd<'_>, op: EpollCtl, fd: BorrowedFd<'_>, events: u32, data: u64) -> io::Result<()> {
    let op = match op {
        EpollCtl::Add => libc::EPOLL_CTL_ADD,
        EpollCtl::Modify => libc::EPOLL_CTL_MOD,
        EpollCtl::Delete => libc::EPOLL_CTL_DEL,
    };
    let mut event = libc::epoll_event { events, u64: data };
    // SAFETY: `event` is a live `epoll_event` the kernel reads (and ignores for a delete); both
    // descriptors are borrowed, open for the call.
    check(unsafe { libc::epoll_ctl(epfd.as_raw_fd(), op, fd.as_raw_fd(), &raw mut event) }).map(drop)
}

/// `epoll_pwait2(2)` on `epfd` into `events`, waiting at most `timeout` (`None`: no limit): how
/// many it filled.
pub(crate) fn epoll_pwait2(epfd: BorrowedFd<'_>, events: &mut [libc::epoll_event], timeout: Option<&libc::timespec>) -> io::Result<usize> {
    let max = libc::c_int::try_from(events.len()).unwrap_or(libc::c_int::MAX);
    let tp = timeout.map_or(ptr::null(), ptr::from_ref);
    // SAFETY: `events` is writable for `max` entries; `tp` is null or a live `timespec`; a null
    // mask leaves the signal mask alone.
    let n = check(unsafe { libc::epoll_pwait2(epfd.as_raw_fd(), events.as_mut_ptr(), max, tp, ptr::null()) })?;
    Ok(usize::try_from(n).unwrap_or(0))
}
