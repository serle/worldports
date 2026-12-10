//! Workers and fork detection on `Host`: a worker forked by the fork server runs its program's
//! `main` with its data and descriptors, and a guard made before a fork fires in the child.
//!
//! Doors: `os.fork_worker`, `os.fork_guard`.

use std::{
    env,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    process, thread,
    time::{Duration, Instant},
};

use outside::Bench;
use worldports::{ChildSafe, ForkGuard, OpenOptions, Os, WorkerError, WorkerExit, WorkerMain, WorkerStart, prelude::*};
use worldports_host::{Host, HostForkGuard, IntoOwnedFd, LibcOs, ManualClock, parts};

worldports_host::enable_workers!();

/// Echoes its data, then the first line of the file it was handed.
struct Echo;

impl<C: Clock> WorkerMain<LibcOs<C>> for Echo {
    fn main(start: WorkerStart<LibcOs<C>>) {
        let mut line = String::from_utf8_lossy(start.data()).into_owned();
        for fd in start.into_fds() {
            let mut file = File::from(fd.into_owned_fd().expect("a descriptor"));
            file.seek(SeekFrom::Start(0)).expect("seek");
            file.read_to_string(&mut line).expect("read");
        }
        print!("{line}");
    }
}

/// Ends with a code of its own.
struct Fail;

impl<O: Os> WorkerMain<O> for Fail {
    fn main(_: WorkerStart<O>) {
        process::exit(3);
    }
}

/// Sleeps past any deadline a test sets.
struct Sleep;

impl<O: Os> WorkerMain<O> for Sleep {
    fn main(_: WorkerStart<O>) {
        thread::sleep(Duration::from_secs(5));
    }
}

#[test]
fn a_worker_runs_its_main_with_the_data_and_descriptors_it_was_given() {
    let dir = env::temp_dir().join(format!("worldports-workers-{}", process::id()));
    Host.fs().create_dir_all(&dir).expect("mkdir");
    let path = dir.join("spx.last");
    let mut file = Host.fs().open(&path, OpenOptions::new().read(true).write(true).create(true)).expect("open");
    file.write_all(b" 6050.25").expect("write");
    let worker = Host.os().fork_worker::<Echo>(b"SPX", &[&file]).expect("a worker");
    assert_eq!(worker.wait(None).expect("wait"), Some(WorkerExit::Code(0)));
    let mut out = String::new();
    worker.output().read_to_string(&mut out).expect("output");
    assert_eq!(out, "SPX 6050.25");
    Host.fs().remove_file(&path).expect("clean up");
    Host.fs().remove_dir(&dir).expect("clean up");
}

#[test]
fn a_workers_end_and_a_deadline_are_reported() {
    let worker = parts! {}.os().fork_worker::<Fail>(b"", &[]).expect("a worker");
    assert!(worker.pid().as_raw() > 0);
    assert_eq!(worker.wait(None).expect("wait"), Some(WorkerExit::Code(3)));
    let sleeper = Host.os().fork_worker::<Sleep>(b"", &[]).expect("a worker");
    let soon = Host.clock().now() + Duration::from_millis(20);
    assert_eq!(sleeper.wait(Some(soon)).expect("wait"), None, "the deadline passes first");
}

#[test]
fn a_workers_deadline_is_read_on_the_worlds_clock() {
    for start in ["2020-01-01T00:00:00Z", "2030-01-01T00:00:00Z"] {
        let w = parts! { clock: ManualClock::at(start) };
        let sleeper = w.os().fork_worker::<Sleep>(b"", &[]).expect("a worker");
        let began = Instant::now();
        assert_eq!(sleeper.wait(Some(w.clock().now() + Duration::from_millis(100))).expect("wait"), None);
        let waited = began.elapsed();
        assert!(waited >= Duration::from_millis(100) && waited < Duration::from_secs(2), "{start}: waited {waited:?}");
    }
}

#[test]
fn a_world_with_no_workers_says_so_and_nothing_ran() {
    let refused = Bench::new().os().fork_worker::<Fail>(b"", &[]).map(drop).unwrap_err();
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
