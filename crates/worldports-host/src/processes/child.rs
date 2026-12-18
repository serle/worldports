//! `LibcChild`: a child's pidfd, its reap word and kept status, and the drop that kills and reaps
//! it within its bound.

use core::{
    fmt,
    mem::{self, ManuallyDrop},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    time::Instant,
};

use super::reap::{self, Claim, REAPED};
use crate::{
    HostForkGuard, Kernel, Leaked, LibcFd, Linux,
    kernel::{self, RawCall, released},
    linux::os as raw,
    threads::Wake,
};
use worldports::{ExitStatus, ForkGuard, Forked, KernelFeature, Leak, Pid, Signal};

/// A child process of [`LibcProcesses`](struct@super::LibcProcesses): its pidfd, the number it
/// had at its start, and its reap state.
///
/// Dropping one that has not been reaped sends it `SIGKILL` and reaps it, waiting at most its
/// `drop_within`; one that does not end in time is left running and reported to the kernel's
/// `leak` hook. In a forked child the drop leaves the pidfd open and signals nothing.
pub struct LibcChild<K: Kernel = Linux> {
    pidfd: ManuallyDrop<LibcFd<K>>,
    pid: Pid,
    /// `RUNNING`, `REAPING` or `REAPED`: one waiter at a time asks the kernel.
    pub(crate) state: AtomicU32,
    /// The status kept once `state` is `REAPED`.
    pub(crate) status: AtomicU32,
    guard: HostForkGuard,
    drop_within: Duration,
}

/// The pause between two looks at a child whose pidfd is readable but whose status is not yet
/// readable: a worker the fork server has not reaped yet.
pub(crate) const NOT_YET_REAPED: Duration = Duration::from_millis(1);

impl<K: Kernel> LibcChild<K> {
    /// The child behind `pidfd`, numbered `pid`.
    pub(crate) fn new(pidfd: LibcFd<K>, pid: Pid, drop_within: Duration) -> Self {
        Self {
            pidfd: ManuallyDrop::new(pidfd),
            pid,
            state: AtomicU32::new(reap::RUNNING),
            status: AtomicU32::new(0),
            guard: HostForkGuard::new(),
            drop_within,
        }
    }

    /// `Forked` in a forked child, which may touch nothing of the parent's children.
    pub(crate) fn unforked(&self) -> io::Result<()> {
        if self.guard.is_forked() { Err(io::Error::other(Forked)) } else { Ok(()) }
    }

    /// The number the child had at its start.
    pub(crate) const fn pid(&self) -> Pid {
        self.pid
    }

    /// The kernel it was made over.
    pub(crate) fn kernel(&self) -> &K {
        self.pidfd.kernel()
    }

    /// Asks the kernel how the child ended: `waitid` for a child of this process; for one that is
    /// not (a worker, the fork server's child), or one another wait reaped first (`ECHILD`), the
    /// pidfd's exit information, which a kernel below its floor does not have.
    pub(crate) fn ask(&self) -> io::Result<Option<ExitStatus>> {
        let k = self.kernel();
        match k.waitid(self.as_fd()) {
            Err(e) if e.raw_os_error() == Some(libc::ECHILD) => {
                kernel::has(k, KernelFeature::PidfdExitInfo)?;
                k.pidfd_get_info(self.as_fd())
            }
            answer => answer,
        }
    }

    /// One look: the kept status, `None` while another waiter reaps or the child runs.
    pub(crate) fn look(&self) -> io::Result<Option<ExitStatus>> {
        match reap::claim(&self.state, &self.status) {
            Claim::Reaped(s) => Ok(Some(s)),
            Claim::Busy => Ok(None),
            Claim::Won => {
                let answer = self.ask();
                reap::settle(&Wake, &self.state, &self.status, answer.as_ref().ok().copied().flatten());
                answer
            }
        }
    }

    /// Ends a child that has not been reaped: `SIGKILL`, then looks until it is reaped or
    /// `drop_within` has passed on the machine's clock.
    fn end(&self) -> bool {
        let k = self.kernel();
        if !k.admits_real(RawCall::Ppoll) {
            return false;
        }
        let _ = k.pidfd_send_signal(self.as_fd(), Signal::KILL);
        let started = Instant::now();
        loop {
            match self.look() {
                Ok(Some(_)) => return true,
                Ok(None) => {}
                Err(_) => return false,
            }
            let left = self.drop_within.saturating_sub(started.elapsed());
            if left.is_zero() {
                return false;
            }
            let step = kernel::timespec(left.min(NOT_YET_REAPED));
            let mut one = [libc::pollfd {
                fd: self.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            let _ = raw::poll(&mut one, Some(&step));
        }
    }
}

/// Ends a child that was never handed out: `SIGKILL`, then `waitid` looks until it is reaped or
/// `within` has passed on the machine's clock. Answers whether it was reaped.
pub(crate) fn kill_and_reap<K: Kernel>(k: &K, pidfd: BorrowedFd<'_>, within: Duration) -> bool {
    if !k.admits_real(RawCall::Ppoll) {
        return false;
    }
    let _ = k.pidfd_send_signal(pidfd, Signal::KILL);
    let started = Instant::now();
    loop {
        match k.waitid(pidfd) {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
        let left = within.saturating_sub(started.elapsed());
        if left.is_zero() {
            return false;
        }
        let step = kernel::timespec(left.min(NOT_YET_REAPED));
        let mut one = [libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let _ = raw::poll(&mut one, Some(&step));
    }
}

impl<K: Kernel> Drop for LibcChild<K> {
    fn drop(&mut self) {
        if self.guard.is_forked() {
            return;
        }
        let kernel = self.kernel().clone();
        let pid = self.pid;
        released(&kernel, "LibcChild::drop", true, &|f| write!(f, "{pid:?}"), || {
            if self.state.load(Ordering::Acquire) == REAPED || self.end() {
                // SAFETY: the field is dropped once, here, and never read after.
                unsafe { ManuallyDrop::drop(&mut self.pidfd) };
                return Ok(());
            }
            self.kernel().leak(Leaked::Child {
                pid: self.pid,
                pidfd: self.pidfd.as_fd(),
            });
            Ok(())
        });
    }
}

impl<K: Kernel> Leak for LibcChild<K> {
    fn leak(self) {
        if !self.guard.is_forked() {
            self.kernel().leak(Leaked::Child {
                pid: self.pid,
                pidfd: self.pidfd.as_fd(),
            });
        }
        mem::forget(self);
    }
}

impl<K: Kernel> AsFd for LibcChild<K> {
    /// The pidfd: readable once the child has ended.
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.pidfd.as_fd()
    }
}

impl<K: Kernel> fmt::Debug for LibcChild<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcChild").field("pid", &self.pid).field("pidfd", &self.pidfd.as_fd()).finish_non_exhaustive()
    }
}
