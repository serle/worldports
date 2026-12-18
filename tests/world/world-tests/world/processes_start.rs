//! What a started child gets, on both starts (`pidfd_spawn` and, with a parent-death signal, the
//! written-out `clone`): every disposition at its default and an empty mask, only the named
//! descriptors, the parent-death signal; and what is refused, reaped or kept: a missing program, a
//! child whose number cannot be read, a number past the descriptor limit, an auto-reaped child,
//! the floor, a child inherited by a fork, and the world's own stdin of each kind; and a child of a
//! world whose environment is replaced, which starts from that environment.
//!
//! Doors: `processes.spawn`, `processes.wait_by`, `processes.stdin`, `processes.read`.

use std::{
    env,
    ffi::{CString, OsString},
    fs, io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    path::PathBuf,
    process,
    sync::OnceLock,
    thread,
    time::Duration,
};

use worldports::{ChildFd, Command, DeviceFloor, Env, ExitStatus, Forked, OpenOptions, Pid, Processes, Reach, Scheduled, Signal, StatusFlag, Stdio, Threads, Timestamp, prelude::*};
use worldports_host::{DeviceLinux, Host, Kernel, LibcChild, Linux, RawCall, SiteObserver, SystemClock, parts};

use crate::{alone, net_messages::in_a_child};

/// The deadline 10 s from now on `Host`'s clock.
fn soon() -> Timestamp {
    Host.clock().now() + Duration::from_secs(10)
}

/// Both starts: with no parent-death signal, and with one.
const STARTS: [Option<Signal>; 2] = [None, Some(Signal::TERM)];

/// The zombies whose parent is this process, by command name.
fn zombies() -> Vec<String> {
    let me = process::id().to_string();
    let mut out = Vec::new();
    for e in fs::read_dir("/proc").expect("proc").flatten() {
        let Ok(stat) = fs::read_to_string(e.path().join("stat")) else { continue };
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else { continue };
        let rest: Vec<&str> = stat[close + 2..].split(' ').collect();
        if rest.first() == Some(&"Z") && rest.get(1) == Some(&me.as_str()) {
            out.push(stat[open + 1..close].to_owned());
        }
    }
    out
}

/// What `script` prints under `sh`, started with `death` as its parent-death signal and `pass`.
fn output(script: &str, death: Option<Signal>, pass: &[ChildFd<'_, worldports_host::LibcProcesses>]) -> String {
    let mut cmd = Command::new("sh");
    cmd.args = vec![OsString::from("-c"), OsString::from(script)];
    cmd.stdout = Stdio::Pipe;
    cmd.parent_death_signal = death;
    let (child, pipes) = Host.processes().spawn(&cmd, pass).expect("spawn");
    let out = pipes.stdout.expect("a piped stdout");
    let (mut text, mut buf) = (Vec::new(), [0u8; 512]);
    while let Some(n) = Host.processes().read_by(&out, &mut buf, soon()).expect("read_by").filter(|&n| n > 0) {
        text.extend_from_slice(&buf[..n]);
    }
    assert_eq!(Host.processes().wait_by(&child, soon()).expect("wait_by"), Some(ExitStatus::Exited(0)));
    String::from_utf8(text).expect("text")
}

/// A kernel whose `pidfd_getpid` fails, as it would with no answer to read.
#[derive(Clone, Copy, Debug, Default)]
struct NoPid;
impl SiteObserver for NoPid {}
// SAFETY: every call but `pidfd_getpid` is `Linux`'s; that one refuses.
unsafe impl Kernel for NoPid {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn pidfd_getpid(&self, _: BorrowedFd<'_>) -> io::Result<Pid> {
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    }
}

/// A child whose number cannot be read is ended and reaped: no zombie is left.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn a_child_whose_number_cannot_be_read_is_ended_and_reaped() {
    if !alone() {
        return;
    }
    let w: Host<SystemClock, NoPid> = Host::with_kernel(NoPid);
    let mut cmd = Command::new("sleep");
    cmd.args = vec![OsString::from("30")];
    assert_eq!(w.processes().spawn(&cmd, &[]).map(drop).map_err(|e| e.raw_os_error()), Err(Some(libc::ENOENT)));
    assert_eq!(zombies(), Vec::<String>::new(), "a zombie was left by the refused spawn");
}

/// A missing program on the written-out start answers `NotFound`, and its child is reaped.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn a_missing_program_on_the_clone_start_is_not_found_and_reaped() {
    if !alone() {
        return;
    }
    let mut cmd = Command::new("/nonexistent/worldports-start");
    cmd.parent_death_signal = Some(Signal::TERM);
    let e = Host.processes().spawn(&cmd, &[]).map(drop).expect_err("refused");
    assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e:?}");
    assert_eq!(zombies(), Vec::<String>::new());
}

/// A signal the program ignores, and one it blocks, are at their default in the child, on both
/// starts; `SIGPIPE` too.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn every_disposition_and_the_mask_are_reset_on_both_starts() {
    if !alone() {
        return;
    }
    // SAFETY: this test's own process ignores `SIGUSR1`.
    unsafe { libc::signal(libc::SIGUSR1, libc::SIG_IGN) };
    // SAFETY: and `SIGPIPE`, as Rust's runtime does.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    let blocked = Host
        .signals()
        .pthread_sigmask(worldports::MaskHow::Block, worldports::SignalSet::EMPTY.with(Signal::USR2))
        .expect("block");
    for death in STARTS {
        let text = output("grep -E 'SigIgn|SigBlk' /proc/self/status | tr -d '\\t'", death, &[]);
        assert_eq!(text, "SigBlk:0000000000000000\nSigIgn:0000000000000000\n", "{death:?}");
    }
    Host.signals().pthread_sigmask(worldports::MaskHow::Set, blocked).expect("restore");
}

/// A descriptor opened without close-on-exec is not seen by the child, on both starts; the passed
/// ones are, at their numbers, even when each sits at the other's number.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn only_the_named_descriptors_reach_the_child() {
    let dir = env::temp_dir().join(format!("worldports-start-{}", process::id()));
    fs::create_dir_all(&dir).expect("dir");
    let (a_path, b_path) = (dir.join("a"), dir.join("b"));
    let open = |p: &PathBuf| Host.fs().open(p, OpenOptions::new().write(true).create(true)).expect("open");
    let (a, b) = (open(&a_path), open(&b_path));
    let path = CString::new(a_path.as_os_str().as_encoded_bytes()).expect("path");
    // SAFETY: a plain `open` with no `O_CLOEXEC`, of a live C string.
    let raw = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY) };
    assert!(raw >= 0, "open");
    // SAFETY: the descriptor just opened, owned by this test from here.
    let stray = unsafe { OwnedFd::from_raw_fd(raw) };
    let (an, bn) = (a.as_raw_fd().cast_unsigned(), b.as_raw_fd().cast_unsigned());
    // A third number past the stray one, so the stray sits in a gap below the highest target.
    let past = stray.as_raw_fd().cast_unsigned() + 3;
    let pass = [ChildFd { fd: &a, number: bn }, ChildFd { fd: &b, number: an }, ChildFd { fd: &a, number: past }];
    for death in STARTS {
        let script = format!("readlink /proc/self/fd/{bn} /proc/self/fd/{an}; ls /proc/self/fd | sort -n | tr '\\n' ' '");
        let text = output(&script, death, &pass);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..2], [a_path.to_str().expect("utf-8"), b_path.to_str().expect("utf-8")], "{death:?}: {text}");
        let listed: Vec<u32> = lines[2].split_whitespace().map(|n| n.parse().expect("a number")).collect();
        let mut numbers = vec![0, 1, 2, an, bn, past];
        numbers.sort_unstable();
        // `ls` holds the directory it reads open, at the lowest free number.
        let mut expected = numbers.clone();
        expected.push((3..).find(|n| !numbers.contains(n)).expect("a free number"));
        expected.sort_unstable();
        assert_eq!(listed, expected, "{death:?}: the stray {} or another reached the child", stray.as_raw_fd());
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The parent-death signal is sent when the thread that started the child ends.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn the_parent_death_signal_fires_when_the_starting_thread_ends() {
    let child = thread::spawn(|| {
        let mut cmd = Command::new("sleep");
        cmd.args = vec![OsString::from("30")];
        cmd.parent_death_signal = Some(Signal::TERM);
        Host.processes().spawn(&cmd, &[]).expect("spawn").0
    })
    .join()
    .expect("the starting thread");
    assert_eq!(Host.processes().wait_by(&child, soon()).expect("wait_by"), Some(ExitStatus::Signalled(Signal::TERM)));
}

/// A passed number at or above the soft descriptor limit, `i32::MAX` included, is refused before
/// anything is built.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn a_number_past_the_descriptor_limit_is_refused() {
    let file = Host.fs().open("/dev/null", OpenOptions::new().read(true)).expect("open");
    let soft = Host.os().getrlimit(worldports::RlimitResource::Nofile).expect("getrlimit").soft.unwrap_or(u64::MAX);
    for number in [i32::MAX.cast_unsigned(), u32::try_from(soft).unwrap_or(u32::MAX)] {
        let pass = [ChildFd { fd: &file, number }];
        let refused = Host.processes().spawn(&Command::new("true"), &pass).map(drop).map_err(|e| e.kind());
        assert_eq!(refused, Err(io::ErrorKind::InvalidInput), "{number}");
    }
}

/// With `SIGCHLD` ignored the kernel reaps the child itself: the status is read from its pidfd,
/// and a world whose floor lacks that answers `Unsupported`.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn an_auto_reaped_child_answers_its_status_and_the_floor_is_kept() {
    if !alone() {
        return;
    }
    // SAFETY: this test's own process.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };
    let mut cmd = Command::new("sh");
    cmd.args = vec![OsString::from("-c"), OsString::from("exit 3")];
    let (child, _) = Host.processes().spawn(&cmd, &[]).expect("spawn");
    let status = Host.processes().wait_by(&child, soon());
    let device: Host<SystemClock, DeviceLinux> = Host::with_kernel(DeviceLinux::on(DeviceFloor::BLUEFIELD));
    let (old, _) = device.processes().spawn(&cmd, &[]).expect("spawn");
    let below = device.processes().wait_by(&old, soon()).map_err(|e| e.kind());
    // SAFETY: as above.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
    assert_eq!(status.expect("wait_by"), Some(ExitStatus::Exited(3)));
    assert_eq!(below, Err(io::ErrorKind::Unsupported));
}

/// A kernel that is slow to read a child's number: the child has ended by then.
#[derive(Clone, Copy, Debug, Default)]
struct LatePid;
impl SiteObserver for LatePid {}
// SAFETY: every call is `Linux`'s; one is made later.
unsafe impl Kernel for LatePid {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn pidfd_getpid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Pid> {
        thread::sleep(Duration::from_millis(100));
        Linux.pidfd_getpid(pidfd)
    }
}

/// With `SIGCHLD` ignored, a child that ends at once is reaped before its number could be read
/// from its pidfd: the start itself tells it, and the child is handed back with its status.
#[test]
#[cfg_attr(miri, ignore = "processes")]
fn an_auto_reaped_child_that_ends_at_once_is_still_handed_back() {
    if !alone() {
        return;
    }
    let w: Host<SystemClock, LatePid> = Host::with_kernel(LatePid);
    let mut cmd = Command::new("sh");
    cmd.args = vec![OsString::from("-c"), OsString::from("exit 3")];
    // SAFETY: this test's own process.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };
    let started = w.processes().spawn(&cmd, &[]);
    let status = started.as_ref().map(|(child, _)| (w.processes().pid(child).is_ok(), w.processes().wait_by(child, soon())));
    // SAFETY: as above.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
    let (has_pid, status) = status.expect("spawn");
    assert!(has_pid);
    assert_eq!(status.expect("wait_by"), Some(ExitStatus::Exited(3)));
}

/// In a forked child, a child its parent started answers `Forked`.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_child_inherited_by_a_fork_answers_forked() {
    if !alone() {
        return;
    }
    static CHILD: OnceLock<LibcChild> = OnceLock::new();
    let mut cmd = Command::new("sleep");
    cmd.args = vec![OsString::from("30")];
    CHILD.get_or_init(|| Host.processes().spawn(&cmd, &[]).expect("spawn").0);
    assert!(in_a_child(|| {
        let child = CHILD.get().expect("set before the fork");
        Host.processes().wait(child).is_err_and(|e| e.get_ref().is_some_and(|e| e.is::<Forked>()))
    }));
    let child = CHILD.get().expect("set");
    Host.signals().pidfd_send_signal(child, Signal::KILL).expect("kill");
    assert_eq!(Host.processes().wait_by(child, soon()).expect("wait_by"), Some(ExitStatus::Signalled(Signal::KILL)));
}

/// The world's own stdin of each kind (an anonymous pipe, a socket, a named FIFO) reads without
/// waiting: nothing yet, then the byte written. A FIFO's reopened description, read with no
/// per-call no-wait flag, stays non-blocking: `fcntl_setfl` refuses to clear the flag.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn the_worlds_own_stdin_of_each_kind_reads_without_waiting() {
    if !alone() {
        return;
    }
    assert!(in_a_child(|| stdin_reads(Writer::Pipe)), "a pipe");
    assert!(in_a_child(|| stdin_reads(Writer::Socket)), "a socket");
    assert!(in_a_child(|| stdin_reads(Writer::Fifo)), "a named FIFO");
}

/// The kind of descriptor a forked child puts on its descriptor 0.
#[derive(Clone, Copy)]
enum Writer {
    Pipe,
    Socket,
    Fifo,
}

/// In a forked child: puts a reader of `kind` on descriptor 0, then reads it through the world.
fn stdin_reads(kind: Writer) -> bool {
    let mut fds = [-1; 2];
    let made = match kind {
        // SAFETY: `fds` is two writable `int`s, filled with new descriptors or left on failure.
        Writer::Pipe => unsafe { libc::pipe(fds.as_mut_ptr()) },
        // SAFETY: as above.
        Writer::Socket => unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) },
        Writer::Fifo => {
            let path = env::temp_dir().join(format!("worldports-fifo-{}", process::id()));
            let Ok(c) = CString::new(path.as_os_str().as_encoded_bytes()) else { return false };
            // SAFETY: `c` is a live C string; the call reads only it.
            unsafe { libc::mkfifo(c.as_ptr(), 0o600) };
            // SAFETY: as above; the reader opens at once with no writer.
            fds[0] = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
            // SAFETY: as above; a reader is open, so the writer opens at once.
            fds[1] = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY) };
            // SAFETY: as above.
            unsafe { libc::unlink(c.as_ptr()) };
            0
        }
    };
    // SAFETY: `fds[0]` is the reader made above; descriptor 0 becomes a copy of it.
    if made != 0 || fds[0] < 0 || fds[1] < 0 || unsafe { libc::dup2(fds[0], 0) } != 0 {
        return false;
    }
    let Ok(input) = Host.processes().stdin() else { return false };
    // An anonymous pipe is read with `RWF_NOWAIT` on a duplicate; a named FIFO is reopened.
    let wanted = match kind {
        Writer::Pipe => "kind: Nowait",
        Writer::Socket => "kind: Socket",
        Writer::Fifo => "kind: Read",
    };
    let chosen = format!("{input:?}").contains(wanted);
    let empty = matches!(Host.processes().read(&input, &mut [0u8; 1]), Ok(None));
    // SAFETY: `fds[1]` is the writer made above; one byte from a live buffer.
    let wrote = unsafe { libc::write(fds[1], b"x".as_ptr().cast(), 1) } == 1;
    let read = matches!(Host.processes().read(&input, &mut [0u8; 1]), Ok(Some(1)));
    let cleared = Host.os().fcntl_setfl(&input, StatusFlag::NonBlock, false).map_err(|e| e.kind());
    let kept = match kind {
        Writer::Fifo => cleared == Err(io::ErrorKind::InvalidInput),
        Writer::Pipe | Writer::Socket => cleared.is_ok(),
    };
    chosen && empty && wrote && read && kept
}

/// An environment of two variables, neither of them the process's: a `PATH` and a feed name.
#[derive(Clone, Copy, Debug)]
struct Replaced;

impl<T: Threads> Scheduled<T> for Replaced {}

impl Env for Replaced {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.vars().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        vec![("PATH".into(), "/usr/bin:/bin".into()), ("SPX_FEED".into(), "replaced".into())]
    }
}

/// A child of a `parts!` world whose `env` is replaced starts from that environment: it sees the
/// world's variables and none of the process's, and `CommandEnv` applies over them.
#[test]
#[cfg_attr(miri, ignore = "a real child")]
fn a_child_starts_from_the_worlds_environment_not_the_processs() {
    assert!(env::var_os("HOME").is_some(), "the process has a variable the world does not");
    let w = parts! { env: Replaced };
    let mut cmd = Command::new("sh");
    cmd.args = vec![OsString::from("-c"), OsString::from(r#"printf '%s|%s|%s' "$SPX_FEED" "${HOME-unset}" "$SPX_ADDED""#)];
    cmd.stdout = Stdio::Pipe;
    cmd.env.set.insert("SPX_ADDED".into(), "added".into());
    let (child, pipes) = w.processes().spawn(&cmd, &[]).expect("spawn");
    let out = pipes.stdout.expect("a piped stdout");
    let (mut text, mut buf) = (Vec::new(), [0u8; 128]);
    while let Some(n) = w.processes().read_by(&out, &mut buf, soon()).expect("read_by").filter(|&n| n > 0) {
        text.extend_from_slice(&buf[..n]);
    }
    assert_eq!(w.processes().wait_by(&child, soon()).expect("wait_by"), Some(ExitStatus::Exited(0)));
    assert_eq!(String::from_utf8(text).expect("text"), "replaced|unset|added");
}
