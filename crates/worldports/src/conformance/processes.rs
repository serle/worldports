//! The child processes' cases: how a child ended, the pipes, the waits, the program's search, a
//! process group, readiness at the end, and a child handle in a forked child.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    format,
    io::{self, ErrorKind},
    sync::Arc,
    vec,
    vec::Vec,
};

use super::{
    Breach, Forker,
    case::{Case, SOON, blocking, is_forked, nothing_by_rescued, nothing_yet_rescued},
    child::in_child,
};
use crate::{ChildOf, ChildPipes, Clock, Command, CommandEnv, Event, ExitStatus, Interest, Os, Pgid, Pid, ProcessGroup, Processes, Signal, Signals, Stdio, Threads, Token, World};

/// A command running `script` under `sh`, its standard streams as given.
fn sh(script: &str, stdin: Stdio, stdout: Stdio) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args = vec![OsString::from("-c"), OsString::from(script)];
    (cmd.stdin, cmd.stdout) = (stdin, stdout);
    cmd
}

/// Spawns `cmd` with nothing passed.
fn spawn<W: World>(w: &W, case: &Case<W::Clock>, cmd: &Command) -> Result<(ChildOf<W>, ChildPipes<W::Processes>), Breach> {
    case.setup("processes.spawn", w.processes().spawn(cmd, &[]))
}

/// Waits for `child` to end, answering its status.
fn ended<W: World>(w: &W, case: &Case<W::Clock>, child: &ChildOf<W>) -> Result<ExitStatus, Breach> {
    let status = case.setup("processes.wait_by", w.processes().wait_by(child, case.after(SOON)))?;
    status.ok_or_else(|| case.breach("processes.wait_by", "answered `None` for a child that ends at once"))
}

/// Checks how children end.
///
/// One that exits 3 answers `Exited(3)`, and a second wait the same; two threads waiting on one
/// child both answer it; one killed by `SIGKILL` answers `Signalled(KILL)`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn child_status<W: World>(w: &W) -> Result<(), Breach> {
    let (case, p) = (Case::new("child_status", w.clock()), w.processes());
    let (child, _) = spawn(w, &case, &sh("exit 3", Stdio::Null, Stdio::Null))?;
    let status = ended(w, &case, &child)?;
    case.ensure(status == ExitStatus::Exited(3), "processes.wait_by", || format!("answered {status:?} for `exit 3`"))?;
    let again = case.served("processes.wait", p.wait(&child))?;
    case.ensure(matches!(again, Ok(Some(ExitStatus::Exited(3)))), "processes.wait", || {
        format!("answered {again:?} for a child already reaped, not its kept status")
    })?;

    let (child, _) = spawn(w, &case, &sh("sleep 0.05; exit 3", Stdio::Null, Stdio::Null))?;
    let child = Arc::new(child);
    let (theirs, mine) = (w.clone(), Arc::clone(&child));
    let mut other = case.setup(
        "threads.spawn",
        w.threads()
            .spawn("case-wait", move || theirs.processes().wait_by(&mine, theirs.clock().now() + SOON).map_err(|e| e.kind())),
    )?;
    let here = p.wait_by(&child, case.after(SOON)).map_err(|e| e.kind());
    let there = case.served("threads.join_by", w.threads().join_by(&mut other, case.after(SOON)))?;
    let here = case.served_kind("processes.wait_by", here)?;
    let both = matches!(here, Ok(Some(ExitStatus::Exited(3)))) && matches!(&there, Ok(Some(Ok(Ok(Some(ExitStatus::Exited(3)))))));
    case.ensure(both, "processes.wait_by", || format!("two waiters answered {here:?} and {there:?}, not both `Exited(3)`"))?;

    let (child, _) = spawn(w, &case, &sh("exec sleep 30", Stdio::Null, Stdio::Null))?;
    case.setup("signals.pidfd_send_signal", w.signals().pidfd_send_signal(&child, Signal::KILL))?;
    let status = ended(w, &case, &child)?;
    case.ensure(status == ExitStatus::Signalled(Signal::KILL), "processes.wait_by", || {
        format!("answered {status:?} for a child killed by `SIGKILL`")
    })
}

/// Returns a rescue that kills the child `pid`, ending its pipes: a pipe call a world left waiting
/// then answers.
fn killing<W: World>(w: &W, pid: Pid) -> impl Fn() + Send + Sync + 'static {
    let signals = w.signals().clone();
    move || drop(signals.kill(pid, Signal::KILL))
}

/// Checks the non-blocking rule of the child processes.
///
/// `wait` on a running child, `read` on a quiet pipe made blocking and `write` on a full pipe made
/// blocking each answer `Ok(None)` at once.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn processes_nothing_yet_is_none<W: World>(w: &W) -> Result<(), Breach> {
    let (case, p) = (Case::new("nothing_yet_is_none", w.clock()), w.processes());
    let (child, pipes) = spawn(w, &case, &sh("exec sleep 30", Stdio::Pipe, Stdio::Pipe))?;
    let (input, out) = (pipes.stdin, pipes.stdout);
    let (Some(input), Some(out)) = (input, out) else {
        return Err(case.breach("processes.spawn", "answered no pipe for a stream set to `Pipe`"));
    };
    case.nothing_yet("processes.wait", || p.wait(&child))?;
    let pid = case.setup("processes.pid", p.pid(&child))?;
    blocking(w, &case, &out)?;
    nothing_yet_rescued(w, &case, "processes.read", || p.read(&out, &mut [0u8; 16]), killing(w, pid))?;
    let chunk = [0u8; 4096];
    let mut filled = false;
    for _ in 0..1024 {
        match case.served("processes.write", case.at_once("processes.write", || p.write(&input, &chunk))?)? {
            Ok(Some(_)) => {}
            Ok(None) => {
                filled = true;
                break;
            }
            Err(e) => return Err(case.breach("processes.write", format!("answered {e} filling a pipe nobody reads"))),
        }
    }
    case.ensure(filled, "processes.write", || "never answered `Ok(None)` on a pipe nobody reads".into())?;
    blocking(w, &case, &input)?;
    nothing_yet_rescued(w, &case, "processes.write", || p.write(&input, &chunk), killing(w, pid))?;
    case.setup("signals.pidfd_send_signal", w.signals().pidfd_send_signal(&child, Signal::KILL))?;
    ended(w, &case, &child).map(drop)
}

/// Checks the child processes' `_by` forms with nothing to do.
///
/// `wait_by` on a running child, `read_by` on a quiet pipe and `write_by` on a full one, both
/// pipes made blocking first, each answer `Ok(None)` at the deadline, and the child is still
/// running after. A pipe call still waiting past its bound is freed by killing the child, so the
/// case reports it instead of hanging.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn wait_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, p) = (Case::new("wait_deadline", w.clock()), w.processes());
    let (child, pipes) = spawn(w, &case, &sh("exec sleep 30", Stdio::Pipe, Stdio::Pipe))?;
    let (Some(input), Some(out)) = (pipes.stdin, pipes.stdout) else {
        return Err(case.breach("processes.spawn", "answered no pipe for a stream set to `Pipe`"));
    };
    case.nothing_by("processes.wait_by", |by| p.wait_by(&child, by))?;
    let pid = case.setup("processes.pid", p.pid(&child))?;
    blocking(w, &case, &out)?;
    nothing_by_rescued(w, &case, "processes.read_by", |by| p.read_by(&out, &mut [0u8; 16], by), killing(w, pid))?;
    let chunk = [0u8; 4096];
    while let Ok(Some(_)) = case.served("processes.write", p.write(&input, &chunk))? {}
    blocking(w, &case, &input)?;
    nothing_by_rescued(w, &case, "processes.write_by", |by| p.write_by(&input, &chunk, by), killing(w, pid))?;
    case.nothing_yet("processes.wait", || p.wait(&child))?;
    case.setup("signals.pidfd_send_signal", w.signals().pidfd_send_signal(&child, Signal::KILL))?;
    ended(w, &case, &child).map(drop)
}

/// Checks that a program on no `PATH` entry, and a path that does not exist, answer `NotFound`,
/// with and without a parent-death signal.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn missing_program<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("missing_program", w.clock());
    for death in [None, Some(Signal::TERM)] {
        for program in ["worldports-no-such-program", "/nonexistent/worldports"] {
            let mut cmd = Command::new(program);
            cmd.parent_death_signal = death;
            let answer = case.served("processes.spawn", w.processes().spawn(&cmd, &[]))?.map(drop).map_err(|e| e.kind());
            case.ensure(answer == Err(ErrorKind::NotFound), "processes.spawn", || {
                format!("answered {answer:?} for {program:?} (parent-death signal {death:?}), not `NotFound`")
            })?;
        }
    }
    Ok(())
}

/// Checks that a program's name is searched on the command's `PATH`, not the parent's: `sh` is not
/// found on a `PATH` of one missing directory, and is found on `/usr/bin:/bin`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn command_path<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("command_path", w.clock());
    let with_path = |path: &str| {
        let mut cmd = sh("exit 0", Stdio::Null, Stdio::Null);
        cmd.env = CommandEnv {
            clear: false,
            set: BTreeMap::from([(OsString::from("PATH"), OsString::from(path))]),
            remove: Vec::new(),
        };
        cmd
    };
    let missing = case
        .served("processes.spawn", w.processes().spawn(&with_path("/nonexistent/worldports"), &[]))?
        .map(drop)
        .map_err(|e| e.kind());
    case.ensure(missing == Err(ErrorKind::NotFound), "processes.spawn", || {
        format!("answered {missing:?} for `sh` on a `PATH` of one missing directory: it searched the parent's")
    })?;
    let (child, _) = spawn(w, &case, &with_path("/usr/bin:/bin"))?;
    let status = ended(w, &case, &child)?;
    case.ensure(status == ExitStatus::Exited(0), "processes.spawn", || format!("ran `sh` found on the command's `PATH` to {status:?}"))
}

/// Checks the pipes: bytes written to `cat`'s stdin come back on its stdout; an empty read
/// answers `Ok(None)`; after the child closes its stdout, `read` answers `Ok(Some(0))`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn pipe_round_trip<W: World>(w: &W) -> Result<(), Breach> {
    let (case, p) = (Case::new("pipe_round_trip", w.clock()), w.processes());
    let (child, pipes) = spawn(w, &case, &sh("exec cat", Stdio::Pipe, Stdio::Pipe))?;
    let (Some(input), Some(out)) = (pipes.stdin, pipes.stdout) else {
        return Err(case.breach("processes.spawn", "answered no pipe for a stream set to `Pipe`"));
    };
    let mut buf = [0u8; 64];
    case.nothing_yet("processes.read", || p.read(&out, &mut buf))?;
    let sent = case.served("processes.write_by", p.write_by(&input, b"SPX 6050.25", case.after(SOON)))?;
    case.ensure(matches!(sent, Ok(Some(11))), "processes.write_by", || format!("answered {sent:?} for 11 bytes into an empty pipe"))?;
    drop(input);
    let mut got = Vec::new();
    loop {
        match case.served("processes.read_by", p.read_by(&out, &mut buf, case.after(SOON)))? {
            Ok(Some(0)) => break,
            Ok(Some(n)) => got.extend_from_slice(&buf[..n]),
            other => return Err(case.breach("processes.read_by", format!("answered {other:?} before `cat` ended its stdout"))),
        }
    }
    case.ensure(got == b"SPX 6050.25", "processes.read_by", || format!("answered {got:?}, not the bytes written"))?;
    ended(w, &case, &child).map(drop)
}

/// Checks a write to a pipe whose reader has gone: `BrokenPipe`, and the process lives on.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn pipe_broken<W: World>(w: &W) -> Result<(), Breach> {
    let (case, p) = (Case::new("pipe_broken", w.clock()), w.processes());
    let (child, pipes) = spawn(w, &case, &sh("exit 0", Stdio::Pipe, Stdio::Null))?;
    let input = pipes.stdin.ok_or_else(|| case.breach("processes.spawn", "answered no pipe for a stream set to `Pipe`"))?;
    ended(w, &case, &child)?;
    let answer: io::Result<_> = p.write(&input, b"SPX");
    let kind = case.served("processes.write", answer)?.map_err(|e| e.kind());
    case.ensure(kind == Err(ErrorKind::BrokenPipe), "processes.write", || {
        format!("answered {kind:?} with the reader gone, not `BrokenPipe`")
    })
}

/// Checks a child in a poller: not readable while it runs, readable once it ends.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn readable_on_exit<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("readable_on_exit", w.clock()), w.os());
    let (child, _) = spawn(w, &case, &sh("sleep 0.1", Stdio::Null, Stdio::Null))?;
    let poller = case.setup("os.poller_create", os.poller_create())?;
    case.setup("os.poller_add", os.poller_add(&poller, &child, Interest::READABLE, Token(7)))?;
    let mut events = [Event::EMPTY; 2];
    case.nothing_yet("os.poller_wait", || os.poller_wait(&poller, &mut events).map(|e| e.map(<[Event]>::len)))?;
    let ready = case
        .served("os.poller_wait_by", os.poller_wait_by(&poller, &mut events, case.after(SOON)))?
        .map(|e| e.map(|e| e.iter().map(|e| e.token()).collect::<Vec<_>>()));
    case.ensure(matches!(&ready, Ok(Some(t)) if t == &[Token(7)]), "os.poller_wait_by", || {
        format!("answered {ready:?} for a child that ended, not its token")
    })?;
    ended(w, &case, &child).map(drop)
}

/// Checks a process group: two children, the second joining the first's new group, share its ID;
/// `killpg` ends both, and a poller over the two reports each.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn process_group<W: World>(w: &W) -> Result<(), Breach> {
    let (case, p, os) = (Case::new("process_group", w.clock()), w.processes(), w.os());
    let mut cmd = sh("exec sleep 30", Stdio::Null, Stdio::Null);
    cmd.process_group = ProcessGroup::New;
    let (leader, _) = spawn(w, &case, &cmd)?;
    let group = Pgid::led_by(case.setup("processes.pid", p.pid(&leader))?);
    cmd.process_group = ProcessGroup::Join(group);
    let (member, _) = spawn(w, &case, &cmd)?;
    let member_pid = case.setup("processes.pid", p.pid(&member))?;
    let joined = case.served("os.getpgid", os.getpgid(member_pid))?;
    case.ensure(matches!(joined, Ok(g) if g == group), "os.getpgid", || {
        format!("answered {joined:?} for a child that joined group {group:?}")
    })?;
    let poller = case.setup("os.poller_create", os.poller_create())?;
    case.setup("os.poller_add", os.poller_add(&poller, &leader, Interest::READABLE, Token(1)))?;
    case.setup("os.poller_add", os.poller_add(&poller, &member, Interest::READABLE, Token(2)))?;
    case.setup("signals.killpg", w.signals().killpg(group, Signal::TERM))?;
    let mut seen = Vec::new();
    let mut events = [Event::EMPTY; 4];
    let end = case.after(SOON);
    while seen.len() < 2 && w.clock().now() < end {
        if let Ok(Some(got)) = case.served("os.poller_wait_by", os.poller_wait_by(&poller, &mut events, end))? {
            for e in got {
                if !seen.contains(&e.token()) {
                    seen.push(e.token());
                }
            }
        }
    }
    seen.sort();
    case.ensure(seen == [Token(1), Token(2)], "os.poller_wait_by", || format!("reported {seen:?} after `killpg`, not both children"))?;
    for child in [&leader, &member] {
        let status = ended(w, &case, child)?;
        case.ensure(status == ExitStatus::Signalled(Signal::TERM), "signals.killpg", || {
            format!("ended a member {status:?}, not by `SIGTERM`")
        })?;
    }
    Ok(())
}

/// Checks a child handle in a forked child: `wait` answers `Forked`, and dropping the handle
/// there leaves the parent's child running.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's check fails.
pub fn child_after_fork<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, p) = (Case::new("child_after_fork", w.clock()), w.processes());
    let (child, _) = spawn(w, &case, &sh("exec sleep 30", Stdio::Null, Stdio::Null))?;
    let mut held = Some(child);
    let checked = in_child(case.name, forker, || {
        let Some(child) = held.take() else {
            return Err(case.breach("processes.wait", "the check ran twice"));
        };
        let answer = case.served("processes.wait", p.wait(&child))?;
        case.ensure(answer.as_ref().is_err_and(is_forked), "processes.wait", || {
            format!("answered {answer:?} in a forked child, not `Forked`")
        })?;
        drop(child);
        Ok(())
    });
    checked?;
    let Some(child) = held else {
        return Err(case.breach("processes.wait", "the forker ran the check in the parent"));
    };
    case.nothing_by("processes.wait_by", |by| p.wait_by(&child, by))?;
    case.setup("signals.pidfd_send_signal", w.signals().pidfd_send_signal(&child, Signal::KILL))?;
    ended(w, &case, &child).map(drop)
}
