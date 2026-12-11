//! Workers: copies of the program forked by the process's fork server, each running one
//! `WorkerMain`, answered as a `LibcChild` with its output pipe.

use std::{
    io,
    os::fd::{AsFd, AsRawFd, OwnedFd},
    vec::Vec,
};

use super::{LibcChild, LibcPipeReader, LibcProcesses, spawn::nonblocking};
use crate::{Kernel, LibcFd, linux::spawn as raw_spawn};
use worldports::{ChildPipes, Clock, Env, Pid, Timestamp, WorkerError, WorkerMain, WorkerRequest, WorkerStart};

/// The bytes in front of a request's data: the count of descriptors, then each one's number.
fn framed(data: &[u8], numbers: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + numbers.len() * 4 + data.len());
    out.extend_from_slice(&u32::try_from(numbers.len()).unwrap_or(u32::MAX).to_ne_bytes());
    for n in numbers {
        out.extend_from_slice(&n.to_ne_bytes());
    }
    out.extend_from_slice(data);
    out
}

/// The numbers and the data a worker was sent, `None` for a frame it did not come with.
fn unframed(bytes: &[u8]) -> Option<(Vec<u32>, &[u8])> {
    let (count, mut rest) = bytes.split_first_chunk::<4>()?;
    let count = usize::try_from(u32::from_ne_bytes(*count)).ok()?;
    let mut numbers = Vec::with_capacity(count.min(rest.len() / 4));
    for _ in 0..count {
        let (n, after) = rest.split_first_chunk::<4>()?;
        numbers.push(u32::from_ne_bytes(*n));
        rest = after;
    }
    Some((numbers, rest))
}

impl<C: Clock, K: Kernel, E: Env + 'static> LibcProcesses<C, K, E> {
    /// Forks a worker running `M` through the process's fork server: `None` when `deadline` has
    /// passed before the request is sent. The exchange with the server is not bounded by it.
    #[expect(clippy::type_complexity, reason = "`Processes::fork_worker_by`'s answer, as the trait writes it")]
    pub(super) fn worker<M: WorkerMain<Self>>(&self, req: &WorkerRequest<'_, Self>, deadline: Timestamp) -> Result<Option<(LibcChild<K>, ChildPipes<Self>)>, WorkerError> {
        if K::for_worker().is_none() {
            return Err(WorkerError::Unavailable(io::Error::other(
                "a worker cannot rebuild this kernel: only a kernel with no state (`Kernel::for_worker`) starts workers",
            )));
        }
        super::spawn::passed_numbers(self.kernel(), req.fds).map_err(WorkerError::Refused)?;
        let server = forkserver::server().map_err(|e| match e {
            forkserver::StartError::Forked => WorkerError::Forked,
            e => WorkerError::Unavailable(io::Error::other(e)),
        })?;
        let fds = req.fds.iter().map(|p| p.fd.as_descriptor().fd()).collect::<io::Result<Vec<_>>>().map_err(WorkerError::Refused)?;
        let numbers: Vec<u32> = req.fds.iter().map(|p| p.number).collect();
        if self.os().passed(deadline) {
            return Ok(None);
        }
        let handle = server.fork(trampoline::<C, K, E, M>, &framed(req.data, &numbers), &fds).map_err(|e| match e {
            forkserver::ForkError::Forked => WorkerError::Forked,
            e if e.may_have_run() => WorkerError::Unanswered(io::Error::other(e)),
            e => WorkerError::Refused(io::Error::other(e)),
        })?;
        let pid = Pid::from_raw(handle.pid()).ok_or_else(|| WorkerError::Unanswered(io::Error::other("the server answered no process ID")))?;
        let (pidfd, output) = handle.into_parts();
        let k = self.kernel();
        let output = LibcFd::new(OwnedFd::from(output), k.clone());
        nonblocking(k, output.as_fd()).map_err(WorkerError::Unanswered)?;
        let child = LibcChild::new(LibcFd::new(pidfd, k.clone()), pid, req.drop_within);
        let pipes = ChildPipes {
            stdin: None,
            stdout: Some(LibcPipeReader::new(output)),
            stderr: None,
        };
        Ok(Some((child, pipes)))
    }
}

/// Runs in the worker: puts the request's descriptors at their numbers, over the kernel
/// [`Kernel::for_worker`] makes from nothing (checked before the fork), and runs `M`'s `main` in
/// a world of its own.
fn trampoline<C, K, E, M>(w: forkserver::Worker)
where
    C: Clock,
    K: Kernel,
    E: Env + 'static,
    M: WorkerMain<LibcProcesses<C, K, E>>,
{
    let kernel = K::for_worker().unwrap_or_else(|| unreachable!("a worker forks only over a kernel it rebuilds"));
    let bytes = w.data().to_vec();
    let Some((numbers, data)) = unframed(&bytes) else {
        unreachable!("a worker's request is framed by `fork_worker_by`")
    };
    let fds = match raw_spawn::place(w.into_fds(), &numbers) {
        Ok(fds) => fds,
        Err(e) => {
            // The worker has no caller to answer: its standard error is the only report.
            #[expect(clippy::print_stderr, reason = "a worker that cannot start reports to its stderr, then exits")]
            {
                eprintln!("worker: its descriptors could not be placed at their numbers: {e}");
            }
            kernel.exit(127);
        }
    };
    debug_assert!(fds.iter().zip(&numbers).all(|(fd, &n)| u32::try_from(fd.as_raw_fd()).ok() == Some(n)));
    let fds = fds.into_iter().map(|fd| LibcFd::new(fd, kernel.clone())).collect();
    let world = M::World::default();
    M::main(&world, WorkerStart::new(data.to_vec(), fds));
}

/// Places the constructor that starts the fork server `Host`'s workers come from.
///
/// The server is forked before `main`, while the program still has one thread. Without it,
/// `Processes::fork_worker_by` answers [`WorkerError::Unavailable`].
///
/// Invoke it once, in the program's own crate (a binary, a test harness), never in a library:
/// linking `worldports-host` starts nothing. `enable_workers!(when = path::to::check)` asks for
/// a server only when `check: fn() -> bool` returns `true`.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::{Processes, WorkerMain, WorkerRequest, WorkerStart, prelude::*};
/// use worldports_host::{Host, LibcProcesses};
///
/// worldports_host::enable_workers!();
///
/// /// Runs in the worker: prints the symbol it was given.
/// struct Quote;
///
/// impl WorkerMain<LibcProcesses> for Quote {
///     type World = Host;
///     fn main(_: &Host, start: WorkerStart<LibcProcesses>) {
///         println!("{} 6050.25", String::from_utf8_lossy(start.data()));
///     }
/// }
///
/// let p = Host.processes();
/// let deadline = Host.clock().now() + Duration::from_secs(10);
/// let (worker, pipes) = p.fork_worker_by::<Quote>(&WorkerRequest::new(b"SPX"), deadline)?.expect("started in time");
/// let out = pipes.stdout.expect("a worker's output");
/// let mut buf = [0u8; 64];
/// let n = p.read_by(&out, &mut buf, deadline)?.expect("printed in time");
/// assert_eq!(&buf[..n], b"SPX 6050.25\n");
/// assert!(p.wait_by(&worker, deadline)?.is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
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

#[cfg(test)]
mod tests {
    use super::{framed, unframed};

    /// A request's numbers and data read back as framed.
    #[test]
    fn a_frame_reads_back() {
        let bytes = framed(b"SPX", &[3, 7]);
        assert_eq!(unframed(&bytes), Some((vec![3, 7], &b"SPX"[..])));
        assert_eq!(unframed(&[1, 0]), None);
    }
}
