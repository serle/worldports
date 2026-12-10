//! `LibcOs`'s waits: `futex_wait`, `poll` and the spins, which read their deadlines on the
//! world's clock and are not calls of the `Kernel` (a simulator models them in its own `Os`).
//!
//! Design: .notes/design/KERNEL.md

use core::sync::atomic::AtomicU32;
use std::{io, os::fd::AsRawFd, vec::Vec};

use super::LibcOs;
use crate::{Kernel, linux::os as raw};
use worldports::{Clock, PollFd, PollFlags, Timestamp, WaitResult};

/// The most `poll` entries converted on the stack; a larger set takes one allocation.
const POLL_ON_STACK: usize = 64;

/// An entry `poll` has not filled: the kernel skips a negative descriptor.
const UNPOLLED: libc::pollfd = libc::pollfd { fd: -1, events: 0, revents: 0 };

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// The relative timeout to `deadline` on this part's clock: zero once it has passed.
    fn timeout_to(&self, deadline: Timestamp) -> libc::timespec {
        crate::kernel::timespec(deadline - self.clock.now())
    }

    /// `futex(FUTEX_WAIT)` until `deadline` on the world's clock.
    #[inline]
    pub(super) fn wait_on(&self, word: &AtomicU32, expected: u32, deadline: Option<Timestamp>) -> WaitResult {
        let ts = deadline.map(|d| self.timeout_to(d));
        match raw::futex_wait(word, expected, ts.as_ref()) {
            Ok(()) => WaitResult::Woken,
            Err(e) => super::wait_result(&e),
        }
    }

    /// `ppoll` until `deadline` on the world's clock.
    #[inline]
    pub(super) fn poll_until(&self, fds: &mut [PollFd<'_, Self>], deadline: Option<Timestamp>) -> io::Result<usize> {
        poll_host(fds, || deadline.map(|d| self.timeout_to(d)))
    }
}

/// `ppoll(2)` of entries whose descriptors are `Host`'s, waiting at most `timeout()`.
///
/// Up to `POLL_ON_STACK` entries are converted on the stack; only a larger set allocates. A
/// foreign resource reads as Linux reads a descriptor it does not know: `POLLNVAL`, at once.
/// The timeout is read after the entries are converted, so a deadline's clock read is as late as
/// it can be, and is skipped when a foreign entry makes the poll answer at once.
#[inline]
pub(crate) fn poll_host<C: Clock, K: Kernel>(fds: &mut [PollFd<'_, LibcOs<C, K>>], timeout: impl FnOnce() -> Option<libc::timespec>) -> io::Result<usize> {
    let mut on_stack = [UNPOLLED; POLL_ON_STACK];
    let mut on_heap = Vec::new();
    let raw_fds = if fds.len() <= POLL_ON_STACK {
        &mut on_stack[..fds.len()]
    } else {
        on_heap.resize(fds.len(), UNPOLLED);
        &mut on_heap[..]
    };
    // The kernel skips a negative descriptor, so a foreign entry is marked here, after the call.
    let mut foreign = 0;
    for (p, r) in fds.iter().zip(raw_fds.iter_mut()) {
        r.events = p.events().bits();
        match p.descriptor().fd() {
            Ok(fd) => r.fd = fd.as_raw_fd(),
            Err(_) => foreign += 1,
        }
    }
    let ts = if foreign > 0 { Some(libc::timespec { tv_sec: 0, tv_nsec: 0 }) } else { timeout() };
    let n = raw::poll(raw_fds, ts.as_ref())?;
    for (p, r) in fds.iter_mut().zip(raw_fds.iter()) {
        let revents = if r.fd < 0 { PollFlags::NVAL } else { PollFlags::from_bits_retain(r.revents) };
        p.set_revents(revents);
    }
    Ok(n + foreign)
}
