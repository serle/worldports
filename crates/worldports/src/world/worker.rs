//! Workers: processes that run one function of the program and exit, started by
//! `Os::fork_worker`.
//!
//! Design: .notes/design/WORLDPORTS.md §05a

use core::fmt;
use std::{io, vec::Vec};

use thiserror::Error;

use super::{Os, Pid, Signal};
use crate::Timestamp;

/// What a worker's `main` is given: the request's bytes and its own copies of the request's
/// descriptors, as its world's types.
pub struct WorkerStart<O: Os> {
    data: Vec<u8>,
    fds: Vec<O::Fd>,
}

impl<O: Os> WorkerStart<O> {
    /// Returns the start of a worker given `data` and `fds`; a world builds it in the worker.
    #[must_use]
    pub const fn new(data: Vec<u8>, fds: Vec<O::Fd>) -> Self {
        Self { data, fds }
    }

    /// Returns the bytes the request carried.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Returns the worker's own copies of the request's descriptors, in the request's order.
    #[must_use]
    pub fn into_fds(self) -> Vec<O::Fd> {
        self.fds
    }
}

impl<O: Os> fmt::Debug for WorkerStart<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerStart").field("data", &self.data.len()).field("fds", &self.fds.len()).finish()
    }
}

/// The program a worker runs: a type whose associated function is the worker's `main`.
///
/// The type is only a name; no value of it is made, in the caller or in the worker. A worker is
/// a copy of the program, so nothing travels to it but the request's bytes and descriptors, which
/// its `main` is given. A program generic over its world implements it for every `Os`:
///
/// ```
/// use worldports::{Os, WorkerMain, WorkerStart};
///
/// /// Prints the symbol it was given.
/// struct Quote;
///
/// impl<O: Os> WorkerMain<O> for Quote {
///     fn main(start: WorkerStart<O>) {
///         println!("{}", String::from_utf8_lossy(start.data()));
///     }
/// }
/// ```
///
/// `os.fork_worker::<Quote>(b"SPX", &[])` starts it. A closure is not a type a program can name,
/// so it cannot be a worker's `main`.
///
/// On a world whose workers are forked from a process started before `main` (a fork
/// server), the worker sees the program's statics as they were at start-up: a `OnceLock` the
/// parent set after start-up is unset in the worker. What the worker needs travels in the
/// request's bytes and descriptors.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a worker's program for `{O}`",
    label = "a worker runs a type's `WorkerMain::main`",
    note = "write `struct Name;` and `impl<O: Os> WorkerMain<O> for Name {{ fn main(start: WorkerStart<O>) {{ .. }} }}`"
)]
pub trait WorkerMain<O: Os> {
    /// Runs in the worker, with the request's bytes and the worker's own copies of its
    /// descriptors. The worker exits with 0 when it returns and 101 when it panics.
    fn main(start: WorkerStart<O>);
}

/// A started worker: its PID, its output, and how it ended.
pub trait Worker: Send + Sync {
    /// Returns the worker's process id.
    fn pid(&self) -> Pid;

    /// Waits until the worker has ended (and been reaped), or until `deadline` on the world's
    /// clock: `None` when it is still running then. With no deadline it waits for the end.
    ///
    /// # Errors
    ///
    /// When the world cannot read the worker's state.
    fn wait(&self, deadline: Option<Timestamp>) -> io::Result<Option<WorkerExit>>;

    /// Returns the worker's standard output and standard error, in the order it wrote them. A
    /// worker that may write more than a pipe holds is read before it is waited for.
    fn output(&self) -> impl io::Read + use<'_, Self>;
}

/// How a worker ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WorkerExit {
    /// It exited with this code: 0 when its `main` returned, 101 when it panicked.
    Code(i32),
    /// A signal killed it.
    Signal(Signal),
}

/// Why a worker did not start, and whether one may have run anyway.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum WorkerError {
    /// No worker can be started here (no fork server, an old kernel, a world without workers):
    /// the caller falls back to another way, or reports it.
    #[error("no worker can be started here")]
    Unavailable(#[source] io::Error),
    /// This process is a forked copy of the one that may start workers.
    #[error("this process is a forked copy of the one that asked")]
    Forked,
    /// The start was refused; no worker ran.
    #[error("the start was refused; no worker ran")]
    Refused(#[source] io::Error),
    /// No answer came: a worker may have run. The request must not be made again.
    #[error("no answer came; a worker may have run")]
    Unanswered(#[source] io::Error),
}

impl WorkerError {
    /// Returns whether a worker may have run for the request: the request is made again only
    /// when this is `false`.
    #[must_use]
    pub const fn may_have_run(&self) -> bool {
        matches!(self, Self::Unanswered(_))
    }
}
