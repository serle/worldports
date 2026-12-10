//! `HostWorker`: a worker process forked by the fork server, behind the contract's trait.
//!
//! Design: .notes/design/WORLDPORTS.md §05a

use core::{fmt, time::Duration};
use std::{
    io::{self, PipeReader},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::process::ExitStatusExt,
    },
    process::ExitStatus,
};

use worldports::{AsDescriptor, Clock, Pid, Signal, Timestamp, Worker, WorkerError, WorkerExit, WorkerMain, WorkerStart};

use crate::{Kernel, LibcFd, LibcOs, SystemClock};

/// `Host`'s worker: the fork server's worker handle, with the world's clock for deadlines.
///
/// Its descriptor is the worker's pidfd, which hangs up once the server has reaped it, so it can
/// be polled for the worker's end with the other descriptors of a loop.
pub struct HostWorker<C: Clock = SystemClock> {
    handle: forkserver::WorkerHandle,
    clock: C,
}

impl<C: Clock> fmt::Debug for HostWorker<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostWorker").field("handle", &self.handle).finish_non_exhaustive()
    }
}

impl<C: Clock> HostWorker<C> {
    /// Returns the fork server's handle of this worker, for what the contract does not cover
    /// (its pidfd and output pipe as owned descriptors).
    #[must_use]
    pub fn into_handle(self) -> forkserver::WorkerHandle {
        self.handle
    }
}

impl<C: Clock> AsFd for HostWorker<C> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.handle.pidfd()
    }
}

/// The longest a single wait asks the server for, when the caller set no deadline.
const FOREVER: Duration = Duration::from_secs(3600);

impl<C: Clock> Worker for HostWorker<C> {
    fn pid(&self) -> Pid {
        Pid::from_raw(self.handle.pid()).unwrap_or_else(|| unreachable!("a worker's pid is positive"))
    }

    fn wait(&self, deadline: Option<Timestamp>) -> io::Result<Option<WorkerExit>> {
        loop {
            let left = deadline.map_or(FOREVER, |d| d - self.clock.now());
            match self.handle.wait(left).map_err(io::Error::other)? {
                Some(status) => return Ok(Some(exit_of(status))),
                None if deadline.is_some() => return Ok(None),
                None => {}
            }
        }
    }

    fn output(&self) -> impl io::Read + use<'_, C> {
        let out: &PipeReader = self.handle.output();
        out
    }
}

/// How the server's status reads as the contract's exit.
fn exit_of(status: ExitStatus) -> WorkerExit {
    match (status.code(), status.signal()) {
        (Some(code), _) => WorkerExit::Code(code),
        (None, Some(signal)) => WorkerExit::Signal(Signal::from_raw(signal)),
        (None, None) => unreachable!("a reaped worker exited or was killed: {status:?}"),
    }
}

/// Forks a worker through the process's fork server, which runs `trampoline::<C, K, M>`; over a
/// kernel a worker cannot rebuild from nothing ([`Kernel::for_worker`]), `Unavailable`.
pub(crate) fn fork_worker<C, K, M>(clock: C, data: &[u8], fds: &[&dyn AsDescriptor<LibcOs<C, K>>]) -> Result<HostWorker<C>, WorkerError>
where
    C: Clock,
    K: Kernel,
    M: WorkerMain<LibcOs<C, K>>,
{
    if K::for_worker().is_none() {
        return Err(WorkerError::Unavailable(io::Error::other(
            "a worker cannot rebuild this kernel: only a kernel with no state (`Kernel::for_worker`) starts workers",
        )));
    }
    let server = forkserver::server().map_err(|e| match e {
        forkserver::StartError::Forked => WorkerError::Forked,
        e => WorkerError::Unavailable(io::Error::other(e)),
    })?;
    let fds = fds.iter().map(|r| r.as_descriptor().fd()).collect::<io::Result<Vec<_>>>().map_err(WorkerError::Refused)?;
    let handle = server.fork(trampoline::<C, K, M>, data, &fds).map_err(|e| match e {
        forkserver::ForkError::Forked => WorkerError::Forked,
        e if e.may_have_run() => WorkerError::Unanswered(io::Error::other(e)),
        e => WorkerError::Refused(io::Error::other(e)),
    })?;
    Ok(HostWorker { handle, clock })
}

/// Runs in the worker: gives `M`'s `main` the request, its descriptors over the kernel
/// [`Kernel::for_worker`] makes from nothing (checked before the fork).
fn trampoline<C, K, M>(w: forkserver::Worker)
where
    C: Clock,
    K: Kernel,
    M: WorkerMain<LibcOs<C, K>>,
{
    let kernel = K::for_worker().unwrap_or_else(|| unreachable!("`fork_worker` forks only over a kernel a worker rebuilds"));
    let data = w.data().to_vec();
    let fds = w.into_fds().into_iter().map(|fd| LibcFd::new(fd, kernel.clone())).collect();
    M::main(WorkerStart::new(data, fds));
}

/// Places the constructor that starts the fork server `Host`'s workers come from, before `main`,
/// while the program still has one thread. Without it, `Os::fork_worker` answers
/// [`WorkerError::Unavailable`].
///
/// Invoke it once, in the program's own crate (a binary, a test harness), never in a library:
/// linking `worldports-host` starts nothing. `enable_workers!(when = path::to::check)` asks for
/// a server only when `check: fn() -> bool` returns `true`.
///
/// ```
/// use worldports::{WorkerMain, WorkerStart, prelude::*};
/// use worldports_host::Host;
///
/// worldports_host::enable_workers!();
///
/// /// Runs in the worker: prints the symbol it was given.
/// struct Quote;
///
/// impl<O: Os> WorkerMain<O> for Quote {
///     fn main(start: WorkerStart<O>) {
///         println!("{} 6050.25", String::from_utf8_lossy(start.data()));
///     }
/// }
///
/// let worker = Host.os().fork_worker::<Quote>(b"SPX", &[]).expect("a worker");
/// let mut out = String::new();
/// std::io::Read::read_to_string(&mut worker.output(), &mut out)?;
/// assert_eq!(out, "SPX 6050.25\n");
/// # Ok::<(), std::io::Error>(())
/// ```
#[macro_export]
macro_rules! enable_workers {
    () => {
        $crate::__forkserver::enable!();
    };
    (when = $wanted:path) => {
        $crate::__forkserver::enable!(when = $wanted);
    };
}
