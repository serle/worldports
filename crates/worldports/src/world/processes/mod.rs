//! The processes part: starting a program or a worker as a child, its pipes, learning how it
//! ended, and ending this process.

mod command;
mod none;
mod worker;

use core::fmt;
use std::io;

#[cfg(feature = "serde")]
pub(crate) use self::command::text::duration as duration_text;
pub use self::command::{ChildFd, Command, CommandEnv, ProcessGroup, Stdio};
pub use self::none::NoProcesses;
pub use self::worker::{WorkerError, WorkerMain, WorkerRequest, WorkerStart};
use super::{AsDescriptor, Descriptors, ExitStatus, Leak, Pid};
use crate::Timestamp;

/// Child processes: a program started by path or name, or a worker (a copy of this program
/// running one entry point), their pipes, and how each ended.
///
/// The handles are inert: a `Child`, a `PipeReader` or a `PipeWriter` has no methods of its own,
/// and every call that enters the kernel is a method of the part. The waits follow the
/// contract's rule: the plain verb never waits and answers `Ok(None)` for "nothing yet"; the
/// `_by(.., deadline)` form waits until it would not answer "nothing yet", or until the
/// deadline, and answers as the plain verb does.
///
/// ```no_run
/// use std::time::Duration;
///
/// use worldports::{Command, ExitStatus, Processes, Stdio, prelude::*};
///
/// /// Runs the end-of-day snapshot of SPXW and answers whether it succeeded.
/// fn snapshot<W: World>(w: &W) -> std::io::Result<bool> {
///     let cmd = Command {
///         args: vec!["--underlying=SPXW".into()],
///         stdout: Stdio::Null,
///         ..Command::new("spx-snapshot")
///     };
///     let (child, _pipes) = w.processes().spawn(&cmd, &[])?;
///     let deadline = w.clock().now() + Duration::from_secs(30);
///     Ok(w.processes().wait_by(&child, deadline)? == Some(ExitStatus::Exited(0)))
/// }
/// ```
///
/// # Implementing it
///
/// `exit` is required, since every world ends its process; every other call has no default.
/// [`NoProcesses`] is the stand-in.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a processes part: it does not implement `Processes`",
    label = "a processes part spawns children and workers, waits for them and ends the process"
)]
pub trait Processes: Descriptors + Clone + Send + Sync + Sized {
    /// A child process: a pidfd, its reap state and its kept status. Dropping one that has not
    /// been reaped kills it and reaps it, waiting at most its `drop_within`.
    type Child: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A non-blocking byte-stream read end: a pipe's, or the process's own standard input.
    type PipeReader: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A non-blocking write end of a pipe.
    type PipeWriter: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A worker's own copy of a descriptor its request passed.
    type InheritedFd: AsDescriptor<Self> + Leak + Send + Sync + 'static;

    /// Starts `cmd` as a child, with `pass`'s descriptors at their numbers, and answers it with
    /// the pipe ends its standard streams asked for.
    ///
    /// Only the standard streams and `pass` cross into the child; every other descriptor is
    /// closed there. The child starts with every signal at its default and an empty mask. A name
    /// with no `/` is searched on the `PATH` of the child's environment.
    ///
    /// # Errors
    ///
    /// `NotFound` for a program on no `PATH` entry or a path that does not exist;
    /// `PermissionDenied` for one the user may not run; `InvalidInput` for a passed number below
    /// 3, at or above the soft `RLIMIT_NOFILE` or 2^20, or given twice; as `pidfd_spawn(3)` and
    /// `pipe2(2)`.
    ///
    /// **A program must not change how `SIGCHLD` is handled while another thread spawns.** A
    /// world on a real system reads once, before the start, whether the kernel reaps the
    /// process's children by itself (`SIGCHLD` ignored, or `SA_NOCLDWAIT`), and picks its way of
    /// starting by the answer. A thread that turns that on between the read and the start can
    /// make `spawn` answer an error (`ESRCH`: the child ended and was reaped before its PID was
    /// read) although the program ran.
    fn spawn(&self, cmd: &Command, pass: &[ChildFd<'_, Self>]) -> io::Result<(Self::Child, ChildPipes<Self>)>;

    /// Reaps `child` if it has ended, and answers how; `Ok(None)` while it runs, or while
    /// another thread is reaping it. After a `Some`, every call answers the same status.
    ///
    /// # Errors
    ///
    /// `Forked` (as the error's payload) in a forked child; as `waitid(2)`.
    fn wait(&self, child: &Self::Child) -> io::Result<Option<ExitStatus>>;

    /// Waits for `child` to end until `deadline` on the world's clock, and answers as
    /// [`Processes::wait`] does: `Ok(None)` at the deadline.
    ///
    /// # Errors
    ///
    /// As [`Processes::wait`]; `Unsupported` where the world cannot wait.
    fn wait_by(&self, child: &Self::Child, deadline: Timestamp) -> io::Result<Option<ExitStatus>>;

    /// Returns the number `child` had at its start, kept for logs: never for signalling, since
    /// the number may name another process once the child is reaped.
    ///
    /// # Errors
    ///
    /// `Forked` (as the error's payload) in a forked child.
    fn pid(&self, child: &Self::Child) -> io::Result<Pid>;

    /// Reads what is waiting in `r` into `buf`: `Ok(None)` when nothing is, `Ok(Some(0))` at end
    /// of file. It never waits, whatever the pipe's own status flags say.
    ///
    /// # Errors
    ///
    /// As `read(2)`.
    fn read(&self, r: &Self::PipeReader, buf: &mut [u8]) -> io::Result<Option<usize>>;

    /// Reads as [`Processes::read`] does, waiting for bytes or the end until `deadline`.
    ///
    /// # Errors
    ///
    /// As [`Processes::read`]; `Unsupported` where the world cannot wait.
    fn read_by(&self, r: &Self::PipeReader, buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<usize>>;

    /// Returns the process's own standard input as a non-blocking reader, whatever kind
    /// descriptor 0 is (a pipe, a terminal, a socket or a file). Descriptor 0's flags are never
    /// changed.
    ///
    /// # Errors
    ///
    /// As `statx(2)` of descriptor 0, and the duplicate or reopen its kind takes.
    fn stdin(&self) -> io::Result<Self::PipeReader>;

    /// Writes what fits of `buf` to `w`: `Ok(None)` when the pipe is full. It never waits,
    /// whatever the pipe's own status flags say.
    ///
    /// # Errors
    ///
    /// `BrokenPipe` when the reader has gone; as `write(2)`.
    fn write(&self, w: &Self::PipeWriter, buf: &[u8]) -> io::Result<Option<usize>>;

    /// Writes as [`Processes::write`] does, waiting for room until `deadline`.
    ///
    /// # Errors
    ///
    /// As [`Processes::write`]; `Unsupported` where the world cannot wait.
    fn write_by(&self, w: &Self::PipeWriter, buf: &[u8], deadline: Timestamp) -> io::Result<Option<usize>>;

    /// Ends the process with `code` (`_exit(2)`): no destructor and no `atexit` handler runs.
    fn exit(&self, code: u8) -> !;

    /// Starts a worker that runs `M`'s [`WorkerMain::main`] with the request, and answers it as
    /// a child with its output pipe: `Ok(None)` when the deadline passed before the request was
    /// sent, in which case a worker may have run and the request must not be repeated blindly. A
    /// world states how far the deadline bounds the exchange after the request is sent: on the
    /// host it does not, so a fork server that has stopped holds the call.
    ///
    /// # Errors
    ///
    /// [`WorkerError`]; [`WorkerError::may_have_run`] says whether the request may be made again.
    #[expect(clippy::type_complexity, reason = "the child, its pipes, the deadline and the refusal are the answer, read at the call")]
    fn fork_worker_by<M: WorkerMain<Self>>(&self, req: &WorkerRequest<'_, Self>, deadline: Timestamp) -> Result<Option<(Self::Child, ChildPipes<Self>)>, WorkerError>;
}

/// The pipe ends a spawn answers: one for each standard stream its command set to
/// [`Stdio::Pipe`].
pub struct ChildPipes<P: Processes> {
    /// The write end of the child's standard input.
    pub stdin: Option<P::PipeWriter>,
    /// The read end of the child's standard output (a worker's standard error too, interleaved).
    pub stdout: Option<P::PipeReader>,
    /// The read end of the child's standard error.
    pub stderr: Option<P::PipeReader>,
}

impl<P: Processes> Default for ChildPipes<P> {
    fn default() -> Self {
        Self {
            stdin: None,
            stdout: None,
            stderr: None,
        }
    }
}

impl<P: Processes> fmt::Debug for ChildPipes<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildPipes")
            .field("stdin", &self.stdin.is_some())
            .field("stdout", &self.stdout.is_some())
            .field("stderr", &self.stderr.is_some())
            .finish()
    }
}
