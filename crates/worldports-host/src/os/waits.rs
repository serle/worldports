//! `LibcOs`'s waits: `futex_wait_by`, `poll` and `poll_by`, the spins, and the `_by` forms of the
//! eventfd's calls and of `waitpid_wall`. Each reads its deadline on the world's clock, and asks
//! its kernel's [`admits_real`](Kernel::admits_real) before it waits for real.

use core::{hint, num::NonZeroUsize, sync::atomic::AtomicU32, time::Duration};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd},
    vec::Vec,
};

use super::LibcOs;
use crate::{
    Kernel,
    kernel::{RawCall, refused, refused_sure, timespec},
    linux::os as raw,
};
use worldports::{Clock, Interest, PollEntry, Readiness, Timestamp, WaitEnd};

/// The most `poll` entries converted on the stack; a larger set takes one allocation.
const POLL_ON_STACK: usize = 64;

/// An entry `poll` has not filled: the kernel skips a negative descriptor.
const UNPOLLED: libc::pollfd = libc::pollfd { fd: -1, events: 0, revents: 0 };

/// How many turns of a spin pass between two reads of the clock.
const SPINS_PER_CLOCK_READ: u32 = 1024;

/// A zero timeout: a look that does not wait.
const NOW: libc::timespec = libc::timespec { tv_sec: 0, tv_nsec: 0 };

/// `poll(2)`'s events for `interest`, or `InvalidInput` for a modifier `ppoll` has no meaning for.
pub(in crate::os) fn events_of(interest: Interest) -> io::Result<i16> {
    if interest.intersects(Interest::EDGE | Interest::ONESHOT) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "`EDGE` and `ONESHOT` are a poller's, not `poll`'s"));
    }
    let mut events = 0;
    for (asked, bit) in [
        (Interest::READABLE, libc::POLLIN | libc::POLLRDHUP),
        (Interest::WRITABLE, libc::POLLOUT),
        (Interest::PRIORITY, libc::POLLPRI),
    ] {
        if interest.contains(asked) {
            events |= bit;
        }
    }
    Ok(events)
}

/// The readiness `poll(2)` reported in `revents`.
pub(in crate::os) fn readiness_of(revents: i16) -> Readiness {
    let mut ready = Readiness::empty();
    for (bit, seen) in [
        (libc::POLLIN, Readiness::READABLE),
        (libc::POLLOUT, Readiness::WRITABLE),
        (libc::POLLPRI, Readiness::PRIORITY),
        (libc::POLLERR | libc::POLLNVAL, Readiness::ERROR),
        (libc::POLLHUP, Readiness::HANGUP),
        (libc::POLLRDHUP, Readiness::READ_CLOSED),
    ] {
        if revents & bit != 0 {
            ready = ready | seen;
        }
    }
    ready
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// The relative timeout to `deadline` on this part's clock: zero once it has passed.
    ///
    /// The kernel counts it in real time, and this part's clock need not move with real time. So
    /// a wait the kernel ends as timed out reads the clock again ([`passed`](Self::passed)), and
    /// waits again for the time then left unless the deadline has passed: "nothing yet" is
    /// answered only once the world's own clock says so.
    pub(super) fn timeout_to(&self, deadline: Timestamp) -> libc::timespec {
        timespec(deadline - self.clock.now())
    }

    /// The time left to `deadline` on this part's clock: zero once it has passed.
    pub(crate) fn left(&self, deadline: Timestamp) -> Duration {
        deadline - self.clock.now()
    }

    /// The time on this part's clock.
    pub(crate) fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// Whether `deadline` has passed on this part's clock.
    pub(crate) fn passed(&self, deadline: Timestamp) -> bool {
        self.clock.now() >= deadline
    }

    /// Asks the kernel whether a real wait may run: `Unsupported` when it may not.
    pub(crate) fn admit_wait(&self, call: RawCall) -> io::Result<()> {
        if self.kernel.admits_real(call) { Ok(()) } else { Err(refused(call)) }
    }

    /// Asks the kernel whether a real wait whose caller has no error may run: a panic when not.
    #[track_caller]
    fn admit_sure(&self, call: RawCall) {
        if !self.kernel.admits_real(call) {
            refused_sure(call);
        }
    }

    /// `ppoll(2)` of `entries`, waiting at most `timeout()`: the number ready, each entry's
    /// readiness set. A foreign resource reads as Linux reads a descriptor it does not know,
    /// `ERROR`, at once. The timeout is read after the entries are converted, so a deadline's
    /// clock read is as late as it can be.
    fn poll_entries(&self, entries: &mut [PollEntry<'_, Self>], timeout: impl FnOnce() -> libc::timespec) -> io::Result<Option<NonZeroUsize>> {
        self.admit_wait(RawCall::Ppoll)?;
        let mut on_stack = [UNPOLLED; POLL_ON_STACK];
        let mut on_heap = Vec::new();
        let raw_fds = if entries.len() <= POLL_ON_STACK {
            &mut on_stack[..entries.len()]
        } else {
            on_heap.resize(entries.len(), UNPOLLED);
            &mut on_heap[..]
        };
        let mut foreign = 0;
        for (p, r) in entries.iter().zip(raw_fds.iter_mut()) {
            r.events = events_of(p.interest)?;
            match p.descriptor().as_descriptor().fd() {
                Ok(fd) => r.fd = fd.as_raw_fd(),
                Err(_) => foreign += 1,
            }
        }
        let ts = if foreign > 0 { NOW } else { timeout() };
        let n = raw::poll(raw_fds, Some(&ts))?;
        for (p, r) in entries.iter_mut().zip(raw_fds.iter()) {
            p.readiness = if r.fd < 0 { Readiness::ERROR } else { readiness_of(r.revents) };
        }
        Ok(NonZeroUsize::new(n + foreign))
    }

    /// `poll`: a look.
    pub(super) fn poll_look(&self, entries: &mut [PollEntry<'_, Self>]) -> io::Result<Option<NonZeroUsize>> {
        self.poll_entries(entries, || NOW)
    }

    /// `poll_by`: waits until an entry is ready or `deadline` has passed on this part's clock,
    /// again for the time left when the kernel's timeout ends sooner than the clock gets there.
    pub(super) fn poll_until(&self, entries: &mut [PollEntry<'_, Self>], deadline: Timestamp) -> io::Result<Option<NonZeroUsize>> {
        loop {
            match self.poll_entries(entries, || self.timeout_to(deadline))? {
                None if !self.passed(deadline) => {}
                answer => return Ok(answer),
            }
        }
    }

    /// Waits until `fd` is ready for `events` or `deadline` has passed on this part's clock:
    /// whether it is. A signal handled during the wait (`EINTR`, which `ppoll` never restarts)
    /// and a timeout the kernel ends before the clock reaches `deadline` wait again for the time
    /// left.
    pub(crate) fn wait_ready(&self, fd: BorrowedFd<'_>, events: i16, deadline: Timestamp) -> io::Result<bool> {
        self.admit_wait(RawCall::Ppoll)?;
        let mut one = [libc::pollfd {
            fd: fd.as_raw_fd(),
            events,
            revents: 0,
        }];
        loop {
            match raw::poll(&mut one, Some(&self.timeout_to(deadline))) {
                Ok(0) if !self.passed(deadline) => {}
                Ok(n) => return Ok(n > 0),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// `ppoll(2)` of one descriptor for `interest`: a look when `deadline` is `None`, else a wait
    /// until it is ready or `deadline` has passed on this part's clock, again for the time left
    /// after a signal (`EINTR`) or a timeout the kernel ends before the clock gets there. `None`
    /// when it is ready for nothing asked and reports no error or hang-up.
    pub(crate) fn poll_one(&self, fd: BorrowedFd<'_>, interest: Interest, deadline: Option<Timestamp>) -> io::Result<Option<Readiness>> {
        self.admit_wait(RawCall::Ppoll)?;
        let mut one = [libc::pollfd {
            fd: fd.as_raw_fd(),
            events: events_of(interest)?,
            revents: 0,
        }];
        loop {
            let timeout = deadline.map_or(NOW, |d| self.timeout_to(d));
            match raw::poll(&mut one, Some(&timeout)) {
                Ok(0) if deadline.is_some_and(|d| !self.passed(d)) => {}
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(readiness_of(one[0].revents))),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Waits on nothing until `deadline` or `step` from now, whichever is sooner: a pause between
    /// two tries of a call no descriptor's readiness announces (a Unix connect to a full backlog).
    pub(crate) fn pause(&self, deadline: Timestamp, step: Duration) -> io::Result<()> {
        self.admit_wait(RawCall::Ppoll)?;
        let left = deadline - self.clock.now();
        let timeout = timespec(left.min(step));
        match raw::poll(&mut [], Some(&timeout)) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Repeats `look` until it answers `Some`, waiting for `fd` to be ready for `events` between
    /// two looks, until `deadline`, where the last look answers.
    pub(crate) fn look_until<T>(&self, fd: BorrowedFd<'_>, events: i16, deadline: Timestamp, mut look: impl FnMut() -> io::Result<Option<T>>) -> io::Result<Option<T>> {
        loop {
            if let Some(v) = look()? {
                return Ok(Some(v));
            }
            if self.passed(deadline) || !self.wait_ready(fd, events, deadline)? {
                return look();
            }
        }
    }

    /// `futex(FUTEX_WAIT)` until `deadline` on the world's clock: `None` only once that clock
    /// has passed it, the wait made again for the time left when the kernel's timeout ends
    /// sooner.
    #[track_caller]
    pub(crate) fn futex_until(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd> {
        self.admit_sure(RawCall::FutexWait);
        loop {
            match raw::futex_wait(word, expected, Some(&self.timeout_to(deadline))) {
                Ok(()) => return Some(WaitEnd::Woken),
                Err(e) => match e.raw_os_error() {
                    Some(libc::EAGAIN) => return Some(WaitEnd::Changed),
                    Some(libc::ETIMEDOUT) if self.passed(deadline) => return None,
                    Some(libc::ETIMEDOUT) => {}
                    _ => return Some(WaitEnd::Interrupted),
                },
            }
        }
    }

    /// `futex(FUTEX_WAIT_BITSET)` as a waiter of `mask` until `deadline` on the world's clock,
    /// as [`futex_until`](Self::futex_until) waits: the kernel's absolute timeout is set again
    /// from the time left on that clock each time it ends sooner.
    #[track_caller]
    pub(super) fn futex_bitset_until(&self, word: &AtomicU32, expected: u32, mask: u32, deadline: Timestamp) -> io::Result<Option<WaitEnd>> {
        self.admit_wait(RawCall::FutexWait)?;
        loop {
            match raw::futex_wait_bitset(word, expected, mask, Some(&raw::monotonic_after(self.left(deadline)))) {
                Ok(()) => return Ok(Some(WaitEnd::Woken)),
                Err(e) => match e.raw_os_error() {
                    Some(libc::EAGAIN) => return Ok(Some(WaitEnd::Changed)),
                    Some(libc::ETIMEDOUT) if self.passed(deadline) => return Ok(None),
                    Some(libc::ETIMEDOUT) => {}
                    _ => return Ok(Some(WaitEnd::Interrupted)),
                },
            }
        }
    }

    /// Spins until `changed` answers `Some`, reading the clock once every
    /// [`SPINS_PER_CLOCK_READ`] turns; once `deadline` has passed, its last answer is the spin's.
    #[track_caller]
    pub(super) fn spin<T>(&self, deadline: Timestamp, mut changed: impl FnMut() -> Option<T>) -> Option<T> {
        self.admit_sure(RawCall::Spin);
        let mut turns = 0_u32;
        loop {
            if let Some(v) = changed() {
                return Some(v);
            }
            turns = turns.wrapping_add(1);
            if turns.is_multiple_of(SPINS_PER_CLOCK_READ) && self.passed(deadline) {
                return changed();
            }
            hint::spin_loop();
        }
    }
}

/// Expands to `LibcOs`'s waits, as items of its `Os` implementation.
macro_rules! wait_impl {
    () => {
        #[inline]
        #[track_caller]
        fn futex_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd> {
            typed!(@sure self, FutexWaitBy, ("while {expected} by {deadline}"), self.futex_until(word, expected, deadline))
        }
        #[inline]
        #[track_caller]
        fn futex_wake(&self, word: &AtomicU32, n: u32) -> u32 {
            typed!(@sure self, FutexWake, ("{n}"), raw::futex_wake(word, n))
        }
        #[inline]
        #[track_caller]
        fn futex_wait_bitset_by(&self, word: &AtomicU32, expected: u32, mask: NonZeroU32, deadline: Timestamp) -> io::Result<Option<WaitEnd>> {
            typed!(self, FutexWaitBitsetBy, ("while {expected} mask {mask:#x} by {deadline}"), self.futex_bitset_until(word, expected, mask.get(), deadline))
        }
        #[inline]
        #[track_caller]
        fn futex_wake_bitset(&self, word: &AtomicU32, n: u32, mask: NonZeroU32) -> io::Result<u32> {
            typed!(self, FutexWakeBitset, ("{n} mask {mask:#x}"), Ok(raw::futex_wake_bitset(word, n, mask.get())))
        }
        #[inline]
        #[track_caller]
        fn spin_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<u32> {
            typed!(@sure self, SpinWaitBy, ("while {expected} by {deadline}"), self.spin(deadline, || Some(word.load(atomic::Ordering::Acquire)).filter(|v| *v != expected)))
        }
        #[inline]
        #[track_caller]
        fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, deadline: Timestamp) -> Option<u64> {
            typed!(@sure self, SpinWait64By, ("while {expected} by {deadline}"), self.spin(deadline, || Some(word.load(atomic::Ordering::Acquire)).filter(|v| *v != expected)))
        }
        #[inline]
        #[track_caller]
        fn spin_until_by<T>(&self, _watch: &[Watched<'_>], deadline: Timestamp, done: impl FnMut() -> Option<T>) -> Option<T> {
            typed!(@sure self, SpinUntilBy, ("by {deadline}"), self.spin(deadline, done))
        }
        #[inline]
        #[track_caller]
        fn mmio_read32(&self, register: Register<'_, u32>) -> u32 {
            // SAFETY: `Register::new`'s contract: an aligned word, mapped while the register lives,
            // with no reference to it.
            typed!(@sure self, MmioRead32, ("{register:?}"), unsafe { register.as_ptr().read_volatile() })
        }
        #[inline]
        #[track_caller]
        fn mmio_read64(&self, register: Register<'_, u64>) -> u64 {
            // SAFETY: `Register::new`'s contract: an aligned word, mapped while the register lives,
            // with no reference to it.
            typed!(@sure self, MmioRead64, ("{register:?}"), unsafe { register.as_ptr().read_volatile() })
        }
        #[inline]
        #[track_caller]
        fn mmio_write32(&self, register: Register<'_, u32>, value: u32) {
            // SAFETY: as `mmio_read32`, for a word its maker promised is writable.
            typed!(@sure self, MmioWrite32, ("{register:?} {value:#x}"), unsafe { register.as_ptr().write_volatile(value) });
        }
        #[inline]
        #[track_caller]
        fn mmio_write64(&self, register: Register<'_, u64>, value: u64) {
            // SAFETY: as `mmio_read64`, for a word its maker promised is writable.
            typed!(@sure self, MmioWrite64, ("{register:?} {value:#x}"), unsafe { register.as_ptr().write_volatile(value) });
        }
        #[inline]
        #[track_caller]
        fn poll(&self, entries: &mut [PollEntry<'_, Self>]) -> io::Result<Option<NonZeroUsize>> {
            let n = entries.len();
            typed!(self, Poll, ("{n} entries"), self.poll_look(entries))
        }
        #[inline]
        #[track_caller]
        fn poll_by(&self, entries: &mut [PollEntry<'_, Self>], deadline: Timestamp) -> io::Result<Option<NonZeroUsize>> {
            let n = entries.len();
            typed!(self, PollBy, ("{n} entries by {deadline}"), self.poll_until(entries, deadline))
        }
        #[inline]
        #[track_caller]
        fn poller_wait<'e>(&self, p: &LibcPoller<K>, events: &'e mut [Event]) -> io::Result<Option<&'e [Event]>> {
            typed!(self, PollerWait, ("{p:?}"), self.poller_waited(p, events, None))
        }
        #[inline]
        #[track_caller]
        fn poller_wait_by<'e>(&self, p: &LibcPoller<K>, events: &'e mut [Event], deadline: Timestamp) -> io::Result<Option<&'e [Event]>> {
            typed!(self, PollerWaitBy, ("{p:?} by {deadline}"), self.poller_waited(p, events, Some(deadline)))
        }
        #[inline]
        #[track_caller]
        fn eventfd_read_by(&self, fd: &(impl AsDescriptor<Self> + ?Sized), deadline: Timestamp) -> io::Result<Option<NonZeroU64>> {
            typed!(self, EventfdReadBy, ("{} by {deadline}", fd.as_descriptor()), {
                let fd = fd.as_descriptor().fd()?;
                self.look_until(fd, libc::POLLIN, deadline, || self.eventfd_take(fd))
            })
        }
        #[inline]
        #[track_caller]
        fn eventfd_write_by(&self, fd: &(impl AsDescriptor<Self> + ?Sized), n: u64, deadline: Timestamp) -> io::Result<Option<()>> {
            typed!(self, EventfdWriteBy, ("{} {n} by {deadline}", fd.as_descriptor()), {
                let fd = self.eventfd_target(fd.as_descriptor())?;
                self.look_until(fd, libc::POLLOUT, deadline, || self.eventfd_add(fd, n))
            })
        }
        #[inline]
        #[track_caller]
        fn waitpid_wall_by(&self, pid: Pid, deadline: Timestamp) -> io::Result<Option<ExitStatus>> {
            typed!(self, WaitpidWallBy, ("{pid:?} by {deadline}"), self.reap_by(pid, deadline))
        }
    };
}

pub(super) use wait_impl;

#[cfg(test)]
mod tests {
    use super::{events_of, readiness_of};
    use worldports::{Interest, Readiness};

    /// Each interest asks its own `poll` bit, with `POLLRDHUP` only beside a read; the poller's modifiers are
    /// refused; each reported bit reads back as its readiness.
    #[test]
    fn interest_and_readiness_map_to_polls_bits() {
        assert_eq!(events_of(Interest::READABLE).ok(), Some(libc::POLLIN | libc::POLLRDHUP));
        assert_eq!(
            events_of(Interest::READABLE | Interest::WRITABLE | Interest::PRIORITY).ok(),
            Some(libc::POLLIN | libc::POLLOUT | libc::POLLPRI | libc::POLLRDHUP)
        );
        assert_eq!(events_of(Interest::WRITABLE).ok(), Some(libc::POLLOUT));
        assert!(events_of(Interest::READABLE | Interest::EDGE).is_err());
        assert!(events_of(Interest::ONESHOT).is_err());
        assert_eq!(readiness_of(libc::POLLIN | libc::POLLHUP), Readiness::READABLE | Readiness::HANGUP);
        assert_eq!(readiness_of(libc::POLLNVAL), Readiness::ERROR);
        assert_eq!(readiness_of(libc::POLLRDHUP), Readiness::READ_CLOSED);
        assert!(readiness_of(0).is_empty());
    }
}
