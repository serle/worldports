//! `Host`'s processes, `LibcProcesses`: children started with `pidfd_spawn(3)`, workers from the
//! fork server, their non-blocking pipes, and the waits on a pidfd.

mod child;
#[cfg(all(test, worldports_loom))]
mod loom_models;
mod pipes;
mod reap;
mod spawn;
mod worker;

use core::{fmt, ptr};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    vec::Vec,
};

pub use self::child::LibcChild;
use self::child::NOT_YET_REAPED;
pub use self::pipes::{LibcPipeReader, LibcPipeWriter};
use self::reap::Claim;
pub use self::spawn::SpawnPlan;
use self::spawn::{Streams, passed_numbers, program_path};
use crate::{
    Kernel, LibcFd, LibcOs, Linux, StdEnv, SystemClock, TypedCall,
    kernel::{Entered, RawCall},
    threads::{Until, Wake},
};
use worldports::{ChildFd, ChildPipes, Clock, Command, Env, ExitStatus, Pid, Processes, SystemCall, Timestamp, WorkerError, WorkerMain, WorkerRequest, processes_calls};

/// [`Host`](struct@crate::Host)'s processes: children over a kernel, a clock and an environment.
///
/// `K` is the kernel ([`Linux`] by default), `C` the world's clock, on which a wait's deadline is
/// read, and `E` the world's environment ([`StdEnv`](struct@StdEnv) by default), from which a child's variables
/// start.
///
/// It is the system calls part, [`LibcOs`], seen as the processes part. A child's environment is
/// its [`Command`]'s `env` resolved against `E`'s variables, so a world whose environment is
/// replaced (`parts! { env: … }`, which hands the processes part a clone of it) starts its
/// children from that environment, not the process's. A child is started with
/// `pidfd_spawn(3)` (or a written-out `clone(2)` start: with a parent-death signal, which it sets
/// before `execve`, and while `SIGCHLD` is ignored, when only the start itself can tell the
/// child's PID), every descriptor but its standard streams and the passed ones closed, every
/// signal at its default and an empty mask. Its handle is its pidfd; one waiter at a time reaps
/// it, and every later wait answers the kept status. Pipe ends are non-blocking on the parent's
/// side only. A worker is forked by the process's fork server: `fork_worker_by`'s deadline is
/// read before the request is sent, and the exchange with the server after it is not bounded by
/// it. Zero-sized over [`SystemClock`], [`Linux`] and [`StdEnv`](struct@StdEnv).
///
/// ```
/// use std::time::Duration;
///
/// use worldports::{Command, ExitStatus, Processes, Stdio, prelude::*};
/// use worldports_host::Host;
///
/// let p = Host.processes();
/// let deadline = Host.clock().now() + Duration::from_secs(10);
/// let cmd = Command {
///     args: vec!["SPX 5912.25".into()],
///     stdout: Stdio::Pipe,
///     ..Command::new("echo")
/// };
/// let (child, pipes) = p.spawn(&cmd, &[])?;
/// let out = pipes.stdout.expect("a piped stdout");
/// let mut buf = [0u8; 32];
/// let n = p.read_by(&out, &mut buf, deadline)?.expect("printed in time");
/// assert_eq!(&buf[..n], b"SPX 5912.25\n");
/// assert_eq!(p.wait_by(&child, deadline)?, Some(ExitStatus::Exited(0)));
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct LibcProcesses<C: Clock = SystemClock, K: Kernel = Linux, E: Env = StdEnv> {
    os: LibcOs<C, K>,
    env: E,
}

/// [`LibcProcesses`](struct@LibcProcesses) over [`SystemClock`] and [`Linux`], as a value:
/// `processes: LibcProcesses`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `processes: LibcProcesses`")]
pub const LibcProcesses: LibcProcesses = LibcProcesses {
    os: LibcOs::with_kernel(SystemClock, Linux),
    env: StdEnv,
};

const _: () = assert!(size_of::<LibcProcesses>() == 0, "`LibcProcesses` is zero-sized over the system clock and Linux");

impl<C: Clock> LibcProcesses<C> {
    /// Returns the processes part on [`Linux`] reading deadlines on `clock`: what `parts!` builds
    /// from the world's clock.
    #[inline]
    #[must_use]
    pub const fn reading(clock: C) -> Self {
        Self {
            os: LibcOs::reading(clock),
            env: StdEnv,
        }
    }
}

impl<C: Clock, K: Kernel> LibcProcesses<C, K> {
    /// Returns the processes part over `kernel`, reading deadlines on `clock`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(clock: C, kernel: K) -> Self {
        Self {
            os: LibcOs::with_kernel(clock, kernel),
            env: StdEnv,
        }
    }

    /// Lends the system calls part `os` as the processes part over its clock and kernel, and the
    /// process's environment, for as long as it lives.
    #[inline]
    pub(crate) const fn lend(os: &LibcOs<C, K>) -> &Self {
        const { assert!(size_of::<Self>() == size_of::<LibcOs<C, K>>() && align_of::<Self>() == align_of::<LibcOs<C, K>>()) };
        // SAFETY: `LibcProcesses<C, K, StdEnv>` is `#[repr(C)]` with its `LibcOs<C, K>` first, at
        // offset 0, and then a `StdEnv`, zero-sized with alignment 1 (asserted after this `impl`),
        // so it has the system calls part's size and alignment (asserted above) and a valid,
        // aligned reference to one is a reference to the other, for the same lifetime; the
        // zero-sized field reads no memory.
        unsafe { &*ptr::from_ref(os).cast::<Self>() }
    }
}

const _: () = assert!(size_of::<StdEnv>() == 0 && align_of::<StdEnv>() == 1, "`StdEnv` adds nothing to a lent processes part");

impl<C: Clock, K: Kernel, E: Env + 'static> LibcProcesses<C, K, E> {
    /// Returns this part with `env` as the environment a child's variables start from: the
    /// world's, for a world whose environment is not the process's.
    #[inline]
    #[must_use]
    pub fn with_env<E2: Env + 'static>(self, env: E2) -> LibcProcesses<C, K, E2> {
        LibcProcesses { os: self.os, env }
    }

    /// Returns the environment a child's variables start from.
    #[inline]
    #[must_use]
    pub const fn env(&self) -> &E {
        &self.env
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        self.os.kernel()
    }

    /// The system calls part this one is a view of.
    const fn os(&self) -> &LibcOs<C, K> {
        &self.os
    }

    /// Makes typed call `M` (`processes.spawn`): tells the kernel it starts, runs `body`, tells
    /// the kernel how it ended. The detail is written only when the kernel asks.
    #[inline(always)]
    #[track_caller]
    fn typed<M: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let info = TypedCall::system::<M>(detail);
        self.kernel().enter(&info)?;
        let entered = Entered::new(self.kernel(), &info);
        let answer = body();
        entered.leave(answer.as_ref().map(drop));
        answer
    }

    /// Starts `cmd`: finds its program, opens its streams, and spawns it with them and `pass`.
    fn spawned(&self, cmd: &Command, pass: &[ChildFd<'_, Self>]) -> io::Result<(LibcChild<K>, ChildPipes<Self>)> {
        let k = self.kernel();
        passed_numbers(k, pass)?;
        let vars = cmd.env.resolve(self.env.vars());
        let path = program_path(k, &cmd.program, &vars)?;
        let streams = Streams::open(k, cmd)?;
        let mut fds: Vec<(BorrowedFd<'_>, u32)> = streams.child.iter().map(|(fd, n)| (fd.as_fd(), *n)).collect();
        for p in pass {
            fds.push((p.fd.as_descriptor().fd()?, p.number));
        }
        let plan = SpawnPlan {
            command: cmd,
            path,
            env: vars,
            fds: &fds,
        };
        let (pidfd, started) = k.pidfd_spawn(&plan)?;
        let pidfd = LibcFd::new(pidfd, k.clone());
        let pid = match started.map_or_else(|| k.pidfd_getpid(pidfd.as_fd()), Ok) {
            Ok(pid) => pid,
            Err(e) => {
                // A child with no number cannot be handed back: it is ended and reaped, not left
                // running or as a zombie.
                child::kill_and_reap(k, pidfd.as_fd(), cmd.drop_within);
                return Err(e);
            }
        };
        let child = LibcChild::new(pidfd, pid, cmd.drop_within);
        let pipes = ChildPipes {
            stdin: streams.stdin.map(LibcPipeWriter::new),
            stdout: streams.stdout.map(LibcPipeReader::new),
            stderr: streams.stderr.map(LibcPipeReader::new),
        };
        Ok((child, pipes))
    }

    /// Waits for `child` until `deadline`: one waiter asks the kernel while the others sleep on
    /// its reap word; between looks, a wait for the pidfd to be readable (the child ended), then
    /// short pauses while its status is not yet readable (a worker the server has not reaped).
    fn waited(&self, child: &LibcChild<K>, deadline: Timestamp) -> io::Result<Option<ExitStatus>> {
        child.unforked()?;
        let (mut ended, mut last) = (false, false);
        loop {
            // Read before the look, so `None` means a look made once the deadline had passed
            // found the child still running.
            let passed = last || self.os.passed(deadline);
            match reap::claim(&child.state, &child.status) {
                Claim::Reaped(s) => return Ok(Some(s)),
                Claim::Busy => {
                    if passed {
                        return Ok(None);
                    }
                    self.os.admit_wait(RawCall::FutexWait)?;
                    // A sleep that reaches the deadline is followed by one more claim: the other
                    // waiter's reap may have ended as the sleep did.
                    last = !reap::sleep_while_reaping(&Until { os: &self.os, deadline }, &child.state);
                    continue;
                }
                Claim::Won => {
                    let answer = child.ask();
                    reap::settle(&Wake, &child.state, &child.status, answer.as_ref().ok().copied().flatten());
                    if let Some(s) = answer? {
                        return Ok(Some(s));
                    }
                }
            }
            if passed {
                return Ok(None);
            }
            if ended {
                // The next pass reads the world's clock: the pauses end with the deadline on it.
                self.os.pause(deadline, NOT_YET_REAPED)?;
            } else {
                // A wait that reached the deadline on the world's clock takes one more look,
                // then answers.
                ended = self.os.wait_ready(child.as_fd(), libc::POLLIN, deadline)?;
                last = !ended;
            }
        }
    }
}

impl<C: Clock, K: Kernel, E: Env> fmt::Debug for LibcProcesses<C, K, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcProcesses")
    }
}

impl<C: Clock, K: Kernel, E: Env + 'static> Processes for LibcProcesses<C, K, E> {
    type Child = LibcChild<K>;
    type PipeReader = LibcPipeReader<K>;
    type PipeWriter = LibcPipeWriter<K>;
    type InheritedFd = LibcFd<K>;

    #[track_caller]
    fn spawn(&self, cmd: &Command, pass: &[ChildFd<'_, Self>]) -> io::Result<(LibcChild<K>, ChildPipes<Self>)> {
        self.typed::<processes_calls::Spawn, _>(&|f| write!(f, "{:?} {} passed", cmd.program, pass.len()), || self.spawned(cmd, pass))
    }

    #[track_caller]
    fn wait(&self, child: &LibcChild<K>) -> io::Result<Option<ExitStatus>> {
        self.typed::<processes_calls::Wait, _>(&|f| write!(f, "{child:?}"), || {
            child.unforked()?;
            child.look()
        })
    }

    #[track_caller]
    fn wait_by(&self, child: &LibcChild<K>, deadline: Timestamp) -> io::Result<Option<ExitStatus>> {
        self.typed::<processes_calls::WaitBy, _>(&|f| write!(f, "{child:?} by {deadline}"), || self.waited(child, deadline))
    }

    #[track_caller]
    fn pid(&self, child: &LibcChild<K>) -> io::Result<Pid> {
        // The number was read once, at the spawn: the call is told, and makes no kernel call.
        self.typed::<processes_calls::ChildPid, _>(&|f| write!(f, "{child:?}"), || {
            child.unforked()?;
            Ok(child.pid())
        })
    }

    #[track_caller]
    fn read(&self, r: &LibcPipeReader<K>, buf: &mut [u8]) -> io::Result<Option<usize>> {
        let len = buf.len();
        self.typed::<processes_calls::Read, _>(&|f| write!(f, "{r:?} {len} bytes"), || r.read(buf))
    }

    #[track_caller]
    fn read_by(&self, r: &LibcPipeReader<K>, buf: &mut [u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        let len = buf.len();
        self.typed::<processes_calls::ReadBy, _>(&|f| write!(f, "{r:?} {len} bytes by {deadline}"), || {
            self.os.look_until(r.as_fd(), libc::POLLIN, deadline, || r.read(buf))
        })
    }

    #[track_caller]
    fn stdin(&self) -> io::Result<LibcPipeReader<K>> {
        self.typed::<processes_calls::Stdin, _>(&|_| Ok(()), || LibcPipeReader::stdin(self.kernel()))
    }

    #[track_caller]
    fn write(&self, w: &LibcPipeWriter<K>, buf: &[u8]) -> io::Result<Option<usize>> {
        let len = buf.len();
        self.typed::<processes_calls::Write, _>(&|f| write!(f, "{w:?} {len} bytes"), || w.write(buf))
    }

    #[track_caller]
    fn write_by(&self, w: &LibcPipeWriter<K>, buf: &[u8], deadline: Timestamp) -> io::Result<Option<usize>> {
        let len = buf.len();
        self.typed::<processes_calls::WriteBy, _>(&|f| write!(f, "{w:?} {len} bytes by {deadline}"), || {
            self.os.look_until(w.as_fd(), libc::POLLOUT, deadline, || w.write(buf))
        })
    }

    #[track_caller]
    fn exit(&self, code: u8) -> ! {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{code}");
        let info = TypedCall::system::<processes_calls::Exit>(&detail).always();
        // The process ends whatever the kernel answers: an exit has no error to return.
        let _ = self.kernel().enter(&info);
        self.kernel().exit(code)
    }

    #[track_caller]
    fn fork_worker_by<M: WorkerMain<Self>>(&self, req: &WorkerRequest<'_, Self>, deadline: Timestamp) -> Result<Option<(LibcChild<K>, ChildPipes<Self>)>, WorkerError> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{} bytes {} fds by {deadline}", req.data.len(), req.fds.len());
        let info = TypedCall::system::<processes_calls::ForkWorkerBy>(&detail);
        self.kernel().enter(&info).map_err(WorkerError::Refused)?;
        let entered = Entered::new(self.kernel(), &info);
        let answer = self.worker::<M>(req, deadline);
        let error = answer.as_ref().err().map(|e| io::Error::other(e.to_string()));
        entered.leave(error.as_ref().map_or(Ok(()), Err));
        answer
    }
}

#[cfg(test)]
mod tests {
    use core::ptr;

    use super::LibcProcesses;
    use crate::{LibcOs, Linux, ManualClock};

    /// A part lent from the system calls part is that part, over a clock with a size of its own.
    #[test]
    fn a_lent_part_is_the_system_calls_part_it_was_lent() {
        let os = LibcOs::with_kernel(ManualClock::at("2026-12-09T14:30:00Z"), Linux);
        let p = LibcProcesses::lend(&os);
        assert!(ptr::eq(p.os(), &raw const os));
        assert_eq!(p.os().clock().wall_anchor(), os.clock().wall_anchor());
    }
}
