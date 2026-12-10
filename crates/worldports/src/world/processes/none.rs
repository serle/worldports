//! `NoProcesses`: the stand-in for a world that starts no process.

use std::{io, process};

use super::{ChildFd, ChildPipes, Command, Processes, WorkerError, WorkerMain, WorkerRequest};
use crate::{
    Timestamp,
    world::{Descriptors, ExitStatus, LibraryFd, Never, Pid, Scheduled, Threads, unsupported},
};

/// The processes of a world that starts none: every call answers `Unsupported`
/// (`fork_worker_by`, [`WorkerError::Unavailable`]), its resources are [`Never`], and its
/// `exit` ends the process.
///
/// ```
/// use worldports::{Command, NoProcesses, Processes};
///
/// let refused = NoProcesses.spawn(&Command::new("spx-snapshot"), &[]).unwrap_err();
/// assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct NoProcesses;

impl Descriptors for NoProcesses {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

impl<T: Threads> Scheduled<T> for NoProcesses {}

impl Processes for NoProcesses {
    type Child = Never;
    type PipeReader = Never;
    type PipeWriter = Never;
    type InheritedFd = Never;

    fn spawn(&self, _cmd: &Command, _pass: &[ChildFd<'_, Self>]) -> io::Result<(Never, ChildPipes<Self>)> {
        Err(unsupported())
    }

    fn wait(&self, child: &Never) -> io::Result<Option<ExitStatus>> {
        child.absurd()
    }

    fn wait_by(&self, child: &Never, _deadline: Timestamp) -> io::Result<Option<ExitStatus>> {
        child.absurd()
    }

    fn pid(&self, child: &Never) -> io::Result<Pid> {
        child.absurd()
    }

    fn read(&self, r: &Never, _buf: &mut [u8]) -> io::Result<Option<usize>> {
        r.absurd()
    }

    fn read_by(&self, r: &Never, _buf: &mut [u8], _deadline: Timestamp) -> io::Result<Option<usize>> {
        r.absurd()
    }

    fn stdin(&self) -> io::Result<Never> {
        Err(unsupported())
    }

    fn write(&self, w: &Never, _buf: &[u8]) -> io::Result<Option<usize>> {
        w.absurd()
    }

    fn write_by(&self, w: &Never, _buf: &[u8], _deadline: Timestamp) -> io::Result<Option<usize>> {
        w.absurd()
    }

    /// Ends the process through std (`exit(3)`): the contract makes no system call of its own,
    /// so the C library's `atexit` handlers run here, though no destructor does.
    fn exit(&self, code: u8) -> ! {
        process::exit(i32::from(code))
    }

    fn fork_worker_by<M: WorkerMain<Self>>(&self, _req: &WorkerRequest<'_, Self>, _deadline: Timestamp) -> Result<Option<(Never, ChildPipes<Self>)>, WorkerError> {
        Err(WorkerError::Unavailable(unsupported()))
    }
}
