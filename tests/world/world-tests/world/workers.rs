//! Workers and fork detection on `Host`: a worker forked by the fork server runs its program's
//! `main` with its data and descriptors at their numbers, and a guard made before a fork fires in
//! the child.
//!
//! Doors: `processes.fork_worker_by`, `os.fork_guard`.

use std::{
    env,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::fd::AsRawFd,
    process, thread,
    time::{Duration, Instant},
};

use outside::Bench;
use worldports::{ChildFd, ChildSafe, ExitStatus, ForkGuard, IntoOwnedFd, NoProcesses, OpenOptions, Processes, Timestamp, WorkerError, WorkerMain, WorkerRequest, WorkerStart, World, prelude::*};
use worldports_host::{Host, HostForkGuard, LibcProcesses, ManualClock, parts};

use crate::clock_waits::Pump;

worldports_host::enable_workers!();

/// Echoes its data, then the number it found its descriptor at and the file's first line.
struct Echo;

impl WorkerMain<LibcProcesses> for Echo {
    type World = Host;
    fn main(_: &Host, start: WorkerStart<LibcProcesses>) {
        let mut line = String::from_utf8_lossy(start.data()).into_owned();
        for fd in start.into_fds() {
            let fd = fd.into_owned_fd().expect("a descriptor");
            line.push_str(&format!(" at {}", fd.as_raw_fd()));
            let mut file = File::from(fd);
            file.seek(SeekFrom::Start(0)).expect("seek");
            file.read_to_string(&mut line).expect("read");
        }
        print!("{line}");
    }
}

/// Ends with a code of its own.
struct Fail;

impl WorkerMain<LibcProcesses> for Fail {
    type World = Host;
    fn main(w: &Host, _: WorkerStart<LibcProcesses>) {
        w.processes().exit(3);
    }
}

/// Sleeps past any deadline a test sets.
struct Sleep;

impl WorkerMain<LibcProcesses> for Sleep {
    type World = Host;
    fn main(_: &Host, _: WorkerStart<LibcProcesses>) {
        thread::sleep(Duration::from_secs(5));
    }
}

/// The bench's worker, which never runs.
struct Nothing;

impl WorkerMain<NoProcesses> for Nothing {
    type World = Bench;
    fn main(_: &Bench, _: WorkerStart<NoProcesses>) {}
}

/// The deadline 10 s from now on `w`'s clock.
fn soon<W: World>(w: &W) -> Timestamp {
    w.clock().now() + Duration::from_secs(10)
}

/// Everything `out` carries until it ends.
fn all_of<W: World>(w: &W, out: &<W::Processes as Processes>::PipeReader) -> String {
    let (mut text, mut buf) = (Vec::new(), [0u8; 256]);
    loop {
        match w.processes().read_by(out, &mut buf, soon(w)).expect("read_by").expect("in time") {
            0 => return String::from_utf8(text).expect("text"),
            n => text.extend_from_slice(&buf[..n]),
        }
    }
}

#[test]
fn a_worker_runs_its_main_with_the_data_and_descriptors_it_was_given() {
    let dir = env::temp_dir().join(format!("worldports-workers-{}", process::id()));
    Host.fs().create_dir_all(&dir).expect("mkdir");
    let path = dir.join("spx.last");
    let mut file = Host.fs().open(&path, OpenOptions::new().read(true).write(true).create(true)).expect("open");
    file.write_all(b" 6050.25").expect("write");
    let fds = [ChildFd { fd: &file, number: 7 }];
    let req = WorkerRequest {
        fds: &fds,
        ..WorkerRequest::new(b"SPX")
    };
    let p = Host.processes();
    let (worker, pipes) = p.fork_worker_by::<Echo>(&req, soon(&Host)).expect("a worker").expect("in time");
    let out = pipes.stdout.expect("a worker's output");
    assert_eq!(all_of(&Host, &out), "SPX at 7 6050.25");
    assert_eq!(p.wait_by(&worker, soon(&Host)).expect("wait_by"), Some(ExitStatus::Exited(0)));
    assert_eq!(p.wait(&worker).expect("wait"), Some(ExitStatus::Exited(0)), "a reaped worker answers its kept status");
    Host.fs().remove_file(&path).expect("clean up");
    Host.fs().remove_dir(&dir).expect("clean up");
}

#[test]
fn a_workers_end_and_a_deadline_are_reported() {
    let p = Host.processes();
    let (worker, _) = p.fork_worker_by::<Fail>(&WorkerRequest::new(b""), soon(&Host)).expect("a worker").expect("in time");
    assert!(p.pid(&worker).expect("pid").as_raw() > 0);
    assert_eq!(p.wait_by(&worker, soon(&Host)).expect("wait_by"), Some(ExitStatus::Exited(3)));
    let (sleeper, _) = p.fork_worker_by::<Sleep>(&WorkerRequest::new(b""), soon(&Host)).expect("a worker").expect("in time");
    let near = Host.clock().now() + Duration::from_millis(20);
    assert_eq!(p.wait_by(&sleeper, near).expect("wait_by"), None, "the deadline passes first");
    assert_eq!(p.wait(&sleeper).expect("wait"), None, "a look answers at once");
}

#[test]
fn a_workers_deadline_is_read_on_the_worlds_clock() {
    let (sleeper, _) = Host.processes().fork_worker_by::<Sleep>(&WorkerRequest::new(b""), soon(&Host)).expect("a worker").expect("in time");
    for start in ["2020-01-01T00:00:00Z", "2030-01-01T00:00:00Z"] {
        let clock = ManualClock::at(start);
        let w = parts! { clock: clock.clone() };
        // The clock moves at the pace of real time: the wait ends when it reaches the deadline.
        let _pump = Pump::start(&clock, 1.0);
        let began = Instant::now();
        assert_eq!(w.processes().wait_by(&sleeper, w.clock().now() + Duration::from_millis(100)).expect("wait_by"), None);
        let waited = began.elapsed();
        assert!(waited >= Duration::from_millis(100) && waited < Duration::from_secs(2), "{start}: waited {waited:?}");
    }
}

#[test]
fn a_deadline_passed_before_the_request_starts_nothing() {
    let past = Host.clock().now();
    assert!(matches!(Host.processes().fork_worker_by::<Sleep>(&WorkerRequest::new(b""), past), Ok(None)));
}

#[test]
fn a_world_with_no_workers_says_so_and_nothing_ran() {
    let w = Bench::new();
    let refused = w.processes().fork_worker_by::<Nothing>(&WorkerRequest::new(b""), soon(&w)).map(drop).unwrap_err();
    assert!(matches!(refused, WorkerError::Unavailable(_)), "{refused:?}");
    assert!(!refused.may_have_run());
}

#[test]
fn a_guard_is_zero_cost_and_fires_only_in_a_fork() {
    assert_eq!(size_of::<HostForkGuard>(), size_of::<childsafe::ForkGuard>());
    let guard = Host.os().fork_guard();
    assert!(!guard.is_forked());
    let held = ChildSafe::new(guard, String::from("SPX"));
    assert_eq!(held.get().map(String::as_str), Ok("SPX"));
    // SAFETY: the child calls only the guard's check, which reads memory, and `_exit`.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        let code = if guard.is_forked() && held.is_forked() { 0 } else { 1 };
        // SAFETY: ends the child without running the parent's exit handlers.
        unsafe { libc::_exit(code) };
    }
    let mut status = 0;
    // SAFETY: `pid` is this process's child; `status` is a writable int.
    assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid);
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "the child saw the fork: {status:#x}");
}
