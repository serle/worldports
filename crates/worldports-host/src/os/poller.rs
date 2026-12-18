//! `LibcOs`'s readiness driver: a poller over `epoll`, fork-guarded, and its waits.

use core::{fmt, mem::ManuallyDrop};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
};

use super::{LibcFd, LibcOs};
use crate::{EpollCtl, HostForkGuard, Kernel, Linux, kernel::RawCall, linux::os as raw};
use worldports::{AsDescriptor, Clock, Event, ForkGuard, Forked, Interest, Leak, Readiness, Timestamp, Token};

/// The events a poller reports at most per wait, converted on the stack.
const EVENTS_ON_STACK: usize = 64;
/// An `epoll_event` the kernel has not written.
const UNWRITTEN: libc::epoll_event = libc::epoll_event { events: 0, u64: 0 };
/// A zero timeout: a look.
const NOW: libc::timespec = libc::timespec { tv_sec: 0, tv_nsec: 0 };

/// A poller [`LibcOs`] made: an `epoll` descriptor and the fork guard of the process that made it.
///
/// In a forked child each call on it answers `Forked`, so the child never changes its parent's
/// interest list, and its drop closes the child's copy of the descriptor and tells no kernel.
pub struct LibcPoller<K: Kernel = Linux> {
    fd: ManuallyDrop<LibcFd<K>>,
    guard: HostForkGuard,
}

impl<K: Kernel> fmt::Debug for LibcPoller<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibcPoller({})", self.fd.as_fd().as_raw_fd())
    }
}

impl<K: Kernel> AsFd for LibcPoller<K> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl<K: Kernel> LibcPoller<K> {
    /// The descriptor, or `Forked` in a forked child.
    fn live(&self) -> io::Result<BorrowedFd<'_>> {
        if self.guard.is_forked() {
            return Err(io::Error::other(Forked));
        }
        Ok(self.fd.as_fd())
    }

    /// Takes the descriptor out, leaving the drop nothing to do.
    fn into_fd(self) -> LibcFd<K> {
        let mut this = ManuallyDrop::new(self);
        // SAFETY: `this` is never dropped, so `fd` is taken once and never used again.
        unsafe { ManuallyDrop::take(&mut this.fd) }
    }
}

impl<K: Kernel> Leak for LibcPoller<K> {
    /// Tells the kernel the descriptor is kept ([`Kernel::leak`]), then forgets it, open.
    #[track_caller]
    fn leak(self) {
        self.into_fd().leak();
    }
}

impl<K: Kernel> Drop for LibcPoller<K> {
    /// Closes the descriptor as [`LibcFd`]'s drop does: through its kernel, or in a forked
    /// child straight through the system, telling no kernel.
    fn drop(&mut self) {
        // SAFETY: `drop` runs once, and nothing reads `fd` after it.
        drop(unsafe { ManuallyDrop::take(&mut self.fd) });
    }
}

/// The `epoll` events of `interest`: the edge and one-shot modifiers as the kernel's bits, and a
/// closed peer's write side asked with a read interest only, so a write interest whose peer has
/// half-closed is not woken again and again.
fn epoll_events(interest: Interest) -> u32 {
    let mut events = 0;
    for (asked, bit) in [
        (Interest::READABLE, libc::EPOLLIN | libc::EPOLLRDHUP),
        (Interest::WRITABLE, libc::EPOLLOUT),
        (Interest::PRIORITY, libc::EPOLLPRI),
        (Interest::EDGE, libc::EPOLLET),
        (Interest::ONESHOT, libc::EPOLLONESHOT),
    ] {
        if interest.contains(asked) {
            events |= bit.cast_unsigned();
        }
    }
    events
}

/// The readiness of `epoll` events `events`.
fn readiness(events: u32) -> Readiness {
    let mut ready = Readiness::empty();
    for (bit, seen) in [
        (libc::EPOLLIN, Readiness::READABLE),
        (libc::EPOLLOUT, Readiness::WRITABLE),
        (libc::EPOLLPRI, Readiness::PRIORITY),
        (libc::EPOLLERR, Readiness::ERROR),
        (libc::EPOLLHUP, Readiness::HANGUP),
        (libc::EPOLLRDHUP, Readiness::READ_CLOSED),
    ] {
        if events & bit.cast_unsigned() != 0 {
            ready = ready | seen;
        }
    }
    ready
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// `poller_create`.
    pub(super) fn poller_made(&self) -> io::Result<LibcPoller<K>> {
        let fd = self.kernel.epoll_create1()?;
        Ok(LibcPoller {
            fd: ManuallyDrop::new(LibcFd::new(fd, self.kernel.clone())),
            guard: HostForkGuard::new(),
        })
    }

    /// `poller_add`, `poller_modify` and `poller_delete`: `op` of `fd` in `p`.
    pub(super) fn poller_changed(&self, p: &LibcPoller<K>, op: EpollCtl, fd: &(impl AsDescriptor<Self> + ?Sized), interest: Interest, token: Token) -> io::Result<()> {
        let epfd = p.live()?;
        let fd = fd.as_descriptor().fd()?;
        self.kernel.epoll_ctl(epfd, op, fd, epoll_events(interest), token.0)
    }

    /// `poller_wait` (`deadline` `None`: a look) and `poller_wait_by`: the ready descriptors in the
    /// front of `events`, or `None` once `deadline` has passed on this part's clock. A signal
    /// during a wait (`EINTR`) is the caller's to see, as `epoll_wait` reports it.
    pub(super) fn poller_waited<'e>(&self, p: &LibcPoller<K>, events: &'e mut [Event], deadline: Option<Timestamp>) -> io::Result<Option<&'e [Event]>> {
        let epfd = p.live()?;
        if events.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no room for an event"));
        }
        self.admit_wait(RawCall::EpollWait)?;
        let mut raw_events = [UNWRITTEN; EVENTS_ON_STACK];
        let room = events.len().min(EVENTS_ON_STACK);
        let n = loop {
            let timeout = deadline.map_or(NOW, |d| self.timeout_to(d));
            let n = raw::epoll_pwait2(epfd, &mut raw_events[..room], Some(&timeout))?;
            // A timeout the kernel ends before this part's clock reaches the deadline waits again.
            if n > 0 || deadline.is_none_or(|d| self.passed(d)) {
                break n;
            }
        };
        for (event, raw) in events.iter_mut().zip(&raw_events[..n]) {
            *event = Event::new(Token(raw.u64), readiness(raw.events));
        }
        Ok((n > 0).then(|| &events[..n]))
    }
}

#[cfg(test)]
mod tests {
    use super::{epoll_events, readiness};
    use worldports::{Interest, Readiness};

    #[test]
    fn interest_and_readiness_convert_to_and_from_the_kernels_bits() {
        let events = epoll_events(Interest::READABLE | Interest::EDGE);
        assert_eq!(events, (libc::EPOLLIN | libc::EPOLLET | libc::EPOLLRDHUP).cast_unsigned());
        assert_eq!(epoll_events(Interest::WRITABLE), libc::EPOLLOUT.cast_unsigned());
        assert_eq!(readiness((libc::EPOLLOUT | libc::EPOLLHUP).cast_unsigned()), Readiness::WRITABLE | Readiness::HANGUP);
    }
}
