//! `SpawnPlan`: a command with its program found, its environment resolved and every descriptor
//! the child gets, at its number; what `Kernel::pidfd_spawn` is given.

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Path, PathBuf},
    vec::Vec,
};

use crate::{
    Fcntl, Kernel, LibcFd,
    kernel::{RawCall, refused},
};
use worldports::{ChildFd, Command, Processes, RlimitResource, Stdio};

/// A start `Kernel::pidfd_spawn` makes: the command, the program's path, the child's whole
/// environment and each descriptor the child gets at its number.
///
/// Only `LibcProcesses` builds one; a kernel that models a spawn reads it.
#[derive(Debug)]
pub struct SpawnPlan<'a> {
    /// The command, for its arguments, directory, group and parent-death signal.
    pub command: &'a Command,
    /// The program: the command's own path, or the `PATH` entry its name was found in.
    pub path: PathBuf,
    /// The child's environment, sorted by name.
    pub env: BTreeMap<OsString, OsString>,
    /// Each descriptor the child gets, and the number it gets it at: its standard streams that
    /// are not inherited, then the passed ones. Every other descriptor is closed in the child.
    pub fds: &'a [(BorrowedFd<'a>, u32)],
}

/// The `PATH` a child with none searches, as `execvp(3)`'s default.
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// Finds `program` as the child would: a name with a `/` is a path; any other is looked up on
/// the `PATH` of the child's environment `env`.
///
/// # Errors
///
/// `NotFound` when no entry holds it; `PermissionDenied` when one holds it but it is not
/// executable; `Unsupported` when the kernel admits no real file call.
pub(crate) fn program_path<K: Kernel>(k: &K, program: &OsStr, env: &BTreeMap<OsString, OsString>) -> io::Result<PathBuf> {
    if program.as_bytes().contains(&b'/') {
        return Ok(PathBuf::from(program));
    }
    if program.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "an empty program name"));
    }
    if !k.admits_real(RawCall::StdFile) {
        return Err(refused(RawCall::StdFile));
    }
    let search = env.get(OsStr::new("PATH")).cloned().unwrap_or_else(|| DEFAULT_PATH.into());
    let mut denied = false;
    for dir in env::split_paths(&search) {
        let dir = if dir.as_os_str().is_empty() { PathBuf::from(".") } else { dir };
        let candidate = dir.join(program);
        match fs::metadata(&candidate) {
            Ok(m) if m.is_file() && m.permissions().mode() & 0o111 != 0 => return Ok(candidate),
            Ok(m) if m.is_file() => denied = true,
            _ => {}
        }
    }
    let kind = if denied { io::ErrorKind::PermissionDenied } else { io::ErrorKind::NotFound };
    Err(io::Error::new(kind, format!("{} is on no `PATH` entry the child can run", Path::new(program).display())))
}

/// The pipe ends and `/dev/null`s a spawn opens for its standard streams: the child's ends,
/// moved to 0, 1 and 2, and the parent's.
pub(crate) struct Streams<K: Kernel> {
    /// The child's ends, at their numbers.
    pub(crate) child: Vec<(LibcFd<K>, u32)>,
    /// The parent's write end of the child's standard input.
    pub(crate) stdin: Option<LibcFd<K>>,
    /// The parent's read end of the child's standard output.
    pub(crate) stdout: Option<LibcFd<K>>,
    /// The parent's read end of the child's standard error.
    pub(crate) stderr: Option<LibcFd<K>>,
}

impl<K: Kernel> Streams<K> {
    /// Opens what `cmd`'s standard streams ask for: a pipe (its parent end non-blocking), or
    /// `/dev/null`; an inherited stream opens nothing.
    pub(crate) fn open(k: &K, cmd: &Command) -> io::Result<Self> {
        let mut s = Self {
            child: Vec::new(),
            stdin: None,
            stdout: None,
            stderr: None,
        };
        for (number, how) in [(0, cmd.stdin), (1, cmd.stdout), (2, cmd.stderr)] {
            match how {
                Stdio::Null => {
                    let flags = if number == 0 { libc::O_RDONLY } else { libc::O_WRONLY } | libc::O_CLOEXEC;
                    let null = k.openat(None, Path::new("/dev/null"), flags, 0)?;
                    s.child.push((LibcFd::new(null, k.clone()), number));
                }
                Stdio::Pipe => {
                    let (read, write) = k.pipe2()?;
                    let (read, write) = (LibcFd::new(read, k.clone()), LibcFd::new(write, k.clone()));
                    let (child, parent) = if number == 0 { (read, write) } else { (write, read) };
                    nonblocking(k, parent.as_fd())?;
                    s.child.push((child, number));
                    match number {
                        0 => s.stdin = Some(parent),
                        1 => s.stdout = Some(parent),
                        _ => s.stderr = Some(parent),
                    }
                }
                _ => {}
            }
        }
        Ok(s)
    }
}

/// Sets `O_NONBLOCK` on `fd`'s description: one the part made, shared with no one.
pub(crate) fn nonblocking<K: Kernel>(k: &K, fd: BorrowedFd<'_>) -> io::Result<()> {
    let flags = k.fcntl(fd, Fcntl::GetFl)?;
    k.fcntl(fd, Fcntl::SetFl(flags | libc::O_NONBLOCK)).map(drop)
}

/// The numbers of `pass`, checked: each at least 3, below the soft `RLIMIT_NOFILE` (no
/// descriptor can sit at or above it, and the start's cost grows with the highest number), and
/// none given twice.
///
/// # Errors
///
/// `InvalidInput` for a number below 3, at or above the limit, or given twice; the limit's read
/// error.
pub(crate) fn passed_numbers<P: Processes, K: Kernel>(k: &K, pass: &[ChildFd<'_, P>]) -> io::Result<()> {
    if pass.is_empty() {
        return Ok(());
    }
    let limit = k.getrlimit(RlimitResource::Nofile)?.soft.unwrap_or(u64::MAX);
    let mut seen = BTreeSet::new();
    for p in pass {
        if p.number < 3 || !seen.insert(p.number) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a passed descriptor's number is below 3 or given twice"));
        }
        if u64::from(p.number) >= limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a passed descriptor's number, {}, is not below the soft RLIMIT_NOFILE, {limit}", p.number),
            ));
        }
    }
    Ok(())
}
