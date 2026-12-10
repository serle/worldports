//! The processes part's call markers and labelled views.

#![expect(clippy::type_complexity, reason = "a view repeats `Processes::fork_worker_by`'s answer as the trait writes it")]

use std::io;

use super::{At, Call, World};
use crate::{
    Timestamp,
    world::{ChildFd, ChildPipes, Command, ExitStatus, Pid, Processes, WorkerError, WorkerMain, WorkerRequest},
};

calls! { Processes = Processes.processes, processes:
    Spawn = "processes.spawn" => fn spawn(cmd: &Command, pass: &[ChildFd<'_, P>]) -> io::Result<(P::Child, ChildPipes<P>)>;
    Wait = "processes.wait" => fn wait(child: &P::Child) -> io::Result<Option<ExitStatus>>;
    WaitBy = "processes.wait_by" => fn wait_by(child: &P::Child, deadline: Timestamp) -> io::Result<Option<ExitStatus>>;
    ChildPid = "processes.pid" => fn pid(child: &P::Child) -> io::Result<Pid>;
    Read = "processes.read" => fn read(r: &P::PipeReader, buf: &mut [u8]) -> io::Result<Option<usize>>;
    ReadBy = "processes.read_by" => fn read_by(r: &P::PipeReader, buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<usize>>;
    Stdin = "processes.stdin" => fn stdin() -> io::Result<P::PipeReader>;
    Write = "processes.write" => fn write(w: &P::PipeWriter, buf: &[u8]) -> io::Result<Option<usize>>;
    WriteBy = "processes.write_by" => fn write_by(w: &P::PipeWriter, buf: &[u8], deadline: Timestamp) -> io::Result<Option<usize>>;
    Exit = "processes.exit" => fn exit(code: u8) -> !;
    ForkWorkerBy = "processes.fork_worker_by" => fn fork_worker_by[M: WorkerMain<P>]::<M>(req: &WorkerRequest<'_, P>, deadline: Timestamp) -> Result<Option<(P::Child, ChildPipes<P>)>, WorkerError>;
}
