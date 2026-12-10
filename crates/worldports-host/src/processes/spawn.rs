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

/// The highest number a passed descriptor may take, plus one: the start closes each number
/// below the highest passed that is not passed, one action apiece where no range close exists,
/// so this caps that list whatever the soft `RLIMIT_NOFILE` is raised to.
pub(crate) const MAX_PASSED_NUMBER: u64 = 1 << 20;

/// The numbers of `pass`, checked: each at least 3, below the soft `RLIMIT_NOFILE` (no
/// descriptor can sit at or above it) and below [`MAX_PASSED_NUMBER`] (the start's cost grows
/// with the highest number), and none given twice.
///
/// # Errors
///
/// `InvalidInput` for a number below 3, at or above either bound, or given twice; the limit's
/// read error.
pub(crate) fn passed_numbers<P: Processes, K: Kernel>(k: &K, pass: &[ChildFd<'_, P>]) -> io::Result<()> {
    if pass.is_empty() {
        return Ok(());
    }
    let limit = k.getrlimit(RlimitResource::Nofile)?.soft.unwrap_or(u64::MAX).min(MAX_PASSED_NUMBER);
    let mut seen = BTreeSet::new();
    for p in pass {
        if p.number < 3 || !seen.insert(p.number) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a passed descriptor's number is below 3 or given twice"));
        }
        if u64::from(p.number) >= limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a passed descriptor's number, {}, is not below {limit}, the lower of the soft RLIMIT_NOFILE and 2^20", p.number),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs::File, io};

    use super::{MAX_PASSED_NUMBER, passed_numbers};
    use crate::{Kernel, LibcProcesses, RawCall, SiteObserver};
    use worldports::{ChildFd, Reach, Rlimit, RlimitResource};

    /// A kernel whose descriptor limit has no soft bound.
    #[derive(Clone, Copy, Debug)]
    struct Unlimited;

    impl SiteObserver for Unlimited {}

    // SAFETY: every call but `getrlimit` is `Linux`'s; that one answers a value and makes nothing.
    unsafe impl Kernel for Unlimited {
        const REACH: Reach = Reach::REAL;
        fn admits_real(&self, _: RawCall) -> bool {
            true
        }
        fn getrlimit(&self, _: RlimitResource) -> io::Result<Rlimit> {
            Ok(Rlimit { soft: None, hard: None })
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "a real descriptor")]
    fn a_passed_number_stops_below_two_to_the_twenty_whatever_the_limit() {
        let null = File::open("/dev/null").expect("/dev/null");
        let top = u32::try_from(MAX_PASSED_NUMBER).expect("2^20");
        let at = |number| [ChildFd::<LibcProcesses> { fd: &null, number }];
        assert!(passed_numbers(&Unlimited, &at(top - 1)).is_ok());
        let refused = passed_numbers(&Unlimited, &at(top)).map_err(|e| e.kind());
        assert_eq!(refused, Err(io::ErrorKind::InvalidInput), "a number past the cap would ask for a million closes");
    }
}
