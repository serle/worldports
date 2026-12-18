//! Child processes on `Host`: a spawned program's end, its pipes, its environment, directory,
//! group and passed descriptors, a refused program, and a child dropped while it runs.
//!
//! Doors: `processes.spawn`, `processes.wait`, `processes.wait_by`, `processes.pid`,
//! `processes.read`, `processes.read_by`, `processes.write_by`, `processes.stdin`.

use std::{
    env,
    ffi::OsString,
    io::{self, Seek, SeekFrom, Write},
    os::fd::AsRawFd,
    process, str,
    time::{Duration, Instant},
};

use worldports::{ChildFd, Command, ExitStatus, Leak, OpenOptions, ProcessGroup, Processes, Signal, Stdio, Timestamp, WorkerMain, WorkerRequest, WorkerStart, World, prelude::*};
use worldports_host::{Host, Kernel, LibcPipeReader, LibcProcesses, SystemClock, parts};

/// The deadline 10 s from now on `Host`'s clock.
fn soon() -> Timestamp {
    Host.clock().now() + Duration::from_secs(10)
}

/// A command running `script` under `/bin/sh`, its output piped.
fn sh(script: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args = vec![OsString::from("-c"), OsString::from(script)];
    cmd.stdout = Stdio::Pipe;
    cmd
}

/// Everything `out` carries until it ends.
fn all_of(out: &LibcPipeReader) -> String {
    let (mut text, mut buf) = (Vec::new(), [0u8; 256]);
    loop {
        match Host.processes().read_by(out, &mut buf, soon()).expect("read_by").expect("in time") {
            0 => return String::from_utf8(text).expect("text"),
            n => text.extend_from_slice(&buf[..n]),
        }
    }
}

/// Runs `cmd` to its end and answers what it wrote and how it ended.
fn run(cmd: &Command) -> (String, ExitStatus) {
    let p = Host.processes();
    let (child, pipes) = p.spawn(cmd, &[]).expect("spawn");
    let out = pipes.stdout.map(|o| all_of(&o)).unwrap_or_default();
    (out, p.wait_by(&child, soon()).expect("wait_by").expect("in time"))
}

/// Makes each of the processes part's typed calls on `w` but `exit`: a spawn with every kind of
/// stream and a passed descriptor, the pipes both ways, the waits, the number, the world's own
/// stdin, and a worker, which a kernel with state refuses.
pub(crate) fn calls<K: Kernel + Default>(w: &Host<SystemClock, K>) {
    let (p, by) = (w.processes(), w.clock().now() + Duration::from_secs(10));
    let null = w.fs().open("/dev/null", OpenOptions::new().read(true)).expect("open");
    let mut cmd = sh("cat; cat <&3 >/dev/null");
    cmd.stdin = Stdio::Pipe;
    cmd.stderr = Stdio::Null;
    let pass = [ChildFd { fd: &null, number: 3 }];
    let (child, pipes) = p.spawn(&cmd, &pass).expect("spawn");
    let (input, out) = (pipes.stdin.expect("stdin"), pipes.stdout.expect("stdout"));
    let _ = p.read(&out, &mut [0u8; 8]).expect("read");
    let _ = p.write(&input, b"SPX").expect("write");
    let _ = p.write_by(&input, b" 6050", by).expect("write_by");
    drop(input);
    while p.read_by(&out, &mut [0u8; 64], by).expect("read_by").is_some_and(|n| n > 0) {}
    let _ = p.pid(&child).expect("pid");
    assert_eq!(p.wait_by(&child, by).expect("wait_by"), Some(ExitStatus::Exited(0)));
    let (running, _) = p.spawn(&sh("exec sleep 30"), &[]).expect("spawn");
    assert_eq!(p.wait(&running).expect("wait"), None);
    drop(running);
    let _ = p.stdin().map(|own| p.read(&own, &mut [0u8; 1]));
    let _ = p.fork_worker_by::<Idle>(&WorkerRequest::new(b""), by);
}

/// The worker [`calls`] asks for, which a kernel with state never starts.
struct Idle;

impl<K: Kernel + Default> WorkerMain<LibcProcesses<SystemClock, K>> for Idle {
    type World = Host<SystemClock, K>;
    fn main(_: &Self::World, _: WorkerStart<LibcProcesses<SystemClock, K>>) {}
}

/// The typed call no test makes in this process, for it ends the process.
pub(crate) const ENDS_THE_PROCESS: &str = "processes.exit";

#[test]
fn a_program_found_on_the_path_runs_and_its_end_is_reported() {
    assert_eq!(run(&Command::new("true")).1, ExitStatus::Exited(0));
    assert_eq!(run(&Command::new("false")).1, ExitStatus::Exited(1));
    assert_eq!(run(&sh("exit 300")).1, ExitStatus::Exited(44), "the kernel keeps the low byte");
    assert_eq!(run(&sh("kill -TERM $$")).1, ExitStatus::Signalled(Signal::TERM));
}

#[test]
fn a_reaped_child_answers_its_kept_status_and_a_running_one_answers_none() {
    let p = Host.processes();
    let (child, _) = p.spawn(&sh("exec sleep 5"), &[]).expect("spawn");
    assert_eq!(p.wait(&child).expect("wait"), None);
    let near = Host.clock().now() + Duration::from_millis(30);
    assert_eq!(p.wait_by(&child, near).expect("wait_by"), None, "the deadline passes first");
    let (quick, _) = p.spawn(&Command::new("true"), &[]).expect("spawn");
    assert_eq!(p.wait_by(&quick, soon()).expect("wait_by"), Some(ExitStatus::Exited(0)));
    assert_eq!(p.wait(&quick).expect("wait"), Some(ExitStatus::Exited(0)));
    assert!(p.pid(&quick).expect("pid").as_raw() > 0);
}

#[test]
fn the_pipes_carry_bytes_both_ways() {
    let p = Host.processes();
    let mut cmd = Command::new("cat");
    cmd.stdin = Stdio::Pipe;
    cmd.stdout = Stdio::Pipe;
    let (child, pipes) = p.spawn(&cmd, &[]).expect("spawn");
    let (input, out) = (pipes.stdin.expect("stdin"), pipes.stdout.expect("stdout"));
    assert_eq!(p.read(&out, &mut [0u8; 8]).expect("read"), None, "nothing yet");
    assert_eq!(p.write_by(&input, b"SPX 6050.25", soon()).expect("write_by"), Some(11));
    drop(input);
    assert_eq!(all_of(&out), "SPX 6050.25");
    assert_eq!(p.wait_by(&child, soon()).expect("wait_by"), Some(ExitStatus::Exited(0)));
}

#[test]
fn the_environment_directory_and_null_streams_are_the_commands() {
    let mut cmd = sh("printf '%s|%s|%s' \"$SPX\" \"$HOME\" \"$(pwd)\"; cat");
    cmd.env.clear = true;
    cmd.env.set.insert("SPX".into(), "6050".into());
    cmd.env.set.insert("PATH".into(), "/usr/bin:/bin".into());
    cmd.cwd = Some("/".into());
    cmd.stdin = Stdio::Null;
    assert_eq!(run(&cmd), ("6050||/".to_owned(), ExitStatus::Exited(0)));
    let mut kept = sh("printf '%s' \"$SPX_STRIKE\"");
    kept.env.set.insert("SPX_STRIKE".into(), "6000".into());
    assert_eq!(run(&kept).0, "6000", "a set variable joins the world's");
}

#[test]
fn a_parent_death_signal_takes_the_written_out_start_with_the_same_effects() {
    let file = Host.fs().open("/proc/self/stat", OpenOptions::new().read(true)).expect("open");
    let mut cmd = sh("printf '%s|%s|' \"$SPX\" \"$(pwd)\"; head -c 1 <&4; grep SigBlk /proc/self/status | tr -d '\\t'");
    cmd.env.set.insert("SPX".into(), "6050".into());
    cmd.cwd = Some("/".into());
    cmd.parent_death_signal = Some(Signal::TERM);
    let (child, pipes) = Host.processes().spawn(&cmd, &[ChildFd { fd: &file, number: 4 }]).expect("spawn");
    let out = all_of(&pipes.stdout.expect("stdout"));
    assert_eq!(Host.processes().wait_by(&child, soon()).expect("wait_by"), Some(ExitStatus::Exited(0)));
    let first = process::id().to_string().chars().next().expect("a digit");
    assert_eq!(out, format!("6050|/|{first}SigBlk:0000000000000000\n"), "environment, directory, descriptor and an empty mask");
}

#[test]
fn a_new_group_is_led_by_the_child() {
    let mut cmd = sh("ps -o pgid= -p $$ | tr -d ' '; echo $$");
    cmd.process_group = ProcessGroup::New;
    let (out, end) = run(&cmd);
    assert_eq!(end, ExitStatus::Exited(0));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.first(), lines.get(1), "its group is its own number: {out:?}");
}

#[test]
fn a_passed_descriptor_is_found_at_its_number() {
    let dir = env::temp_dir().join(format!("worldports-processes-{}", process::id()));
    Host.fs().create_dir_all(&dir).expect("mkdir");
    let path = dir.join("spx.close");
    let mut file = Host.fs().open(&path, OpenOptions::new().read(true).write(true).create(true)).expect("open");
    file.write_all(b"6050.25").expect("write");
    file.seek(SeekFrom::Start(0)).expect("seek");
    let pass = [ChildFd { fd: &file, number: 5 }];
    let (child, pipes) = Host.processes().spawn(&sh("cat <&5"), &pass).expect("spawn");
    assert_eq!(all_of(&pipes.stdout.expect("stdout")), "6050.25");
    assert_eq!(Host.processes().wait_by(&child, soon()).expect("wait_by"), Some(ExitStatus::Exited(0)));
    assert!(file.as_raw_fd() >= 0, "the parent keeps its own descriptor");
    Host.fs().remove_file(&path).expect("clean up");
    Host.fs().remove_dir(&dir).expect("clean up");
}

#[test]
fn a_bad_pass_or_program_is_refused_before_anything_runs() {
    let p = Host.processes();
    let missing = p.spawn(&Command::new("worldports-no-such-program"), &[]).map(drop).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    let file = Host.fs().open("/dev/null", OpenOptions::new().read(true)).expect("open");
    let low = [ChildFd { fd: &file, number: 2 }];
    assert_eq!(p.spawn(&Command::new("true"), &low).map(drop).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    let twice = [ChildFd { fd: &file, number: 4 }, ChildFd { fd: &file, number: 4 }];
    assert_eq!(p.spawn(&Command::new("true"), &twice).map(drop).unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn a_child_dropped_while_it_runs_is_ended_within_its_bound() {
    let p = Host.processes();
    let mut cmd = sh("echo $$; exec sleep 30");
    cmd.drop_within = Duration::from_secs(2);
    let (child, pipes) = p.spawn(&cmd, &[]).expect("spawn");
    let out = pipes.stdout.expect("stdout");
    let mut buf = [0u8; 32];
    let n = p.read_by(&out, &mut buf, soon()).expect("read_by").expect("in time");
    let pid: i32 = str::from_utf8(&buf[..n]).expect("text").trim().parse().expect("a pid");
    let began = Instant::now();
    drop(child);
    assert!(began.elapsed() < Duration::from_secs(2), "dropped in {:?}", began.elapsed());
    // SAFETY: signal 0 only asks whether the number names a process.
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    assert!(!alive, "the child was ended and reaped");
}

#[test]
fn a_leaked_child_is_left_running() {
    let p = Host.processes();
    // It outlives the test, so it holds none of the test's streams.
    let mut cmd = sh("exec sleep 0.2");
    (cmd.stdin, cmd.stdout, cmd.stderr) = (Stdio::Null, Stdio::Null, Stdio::Null);
    let (child, _) = p.spawn(&cmd, &[]).expect("spawn");
    let pid = p.pid(&child).expect("pid");
    child.leak();
    // SAFETY: signal 0 only asks whether the number names a process.
    assert_eq!(unsafe { libc::kill(pid.as_raw(), 0) }, 0, "still running");
}

#[test]
fn the_worlds_own_stdin_is_a_reader_of_its_kind() {
    let input = Host.processes().stdin().expect("stdin");
    // Whatever stdin is (a terminal, `/dev/null`, a pipe, a file), a read answers at once:
    // bytes, the end, or nothing yet.
    let answered = Host.processes().read(&input, &mut [0u8; 1]);
    assert!(answered.is_ok(), "{answered:?}");
}

#[test]
fn parts_lend_the_hosts_processes() {
    let w = parts! {};
    let (child, _) = w.processes().spawn(&Command::new("true"), &[]).expect("spawn");
    assert_eq!(w.processes().wait_by(&child, w.clock().now() + Duration::from_secs(10)).expect("wait_by"), Some(ExitStatus::Exited(0)));
}
