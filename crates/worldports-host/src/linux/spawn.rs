//! Starting a child and learning how it ended: `pidfd_spawn(3)`, the written-out `clone(2)` start
//! that a parent-death signal, or a process that does not keep its ended children, takes,
//! `pipe2(2)`, `waitid(2)` on a pidfd, `PIDFD_GET_INFO`, and `pidfd_send_signal(2)`.

mod plan;
mod vfork;

use core::{
    ffi::{c_char, c_int, c_long},
    mem::MaybeUninit,
    ptr,
};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
    vec::Vec,
};

pub(crate) use self::plan::Prepared;
use super::os::{check, owned};
use crate::SpawnPlan;
use worldports::{ExitStatus, Pid, Signal};

unsafe extern "C" {
    /// glibc 2.39's `pidfd_spawn(3)`: `posix_spawn` answering a pidfd. Its answer is an error
    /// number, 0 on success.
    fn pidfd_spawn(
        pidfd: *mut c_int,
        path: *const c_char,
        actions: *const libc::posix_spawn_file_actions_t,
        attrs: *const libc::posix_spawnattr_t,
        argv: *const *const c_char,
        envp: *const *const c_char,
    ) -> c_int;
}

/// Starts `plan`'s program and answers its pidfd, close-on-exec, and its PID where the start
/// itself gives it: the written-out start does, and `pidfd_spawn(3)` does not.
///
/// The written-out start is taken for a command with a parent-death signal, which needs it, and
/// when the kernel reaps this process's children itself ([`reaps_children`]): such a child may
/// have ended and been reaped before its PID could be read from its pidfd, which then answers
/// `ESRCH`.
pub(crate) fn spawn(plan: &SpawnPlan<'_>) -> io::Result<(OwnedFd, Option<Pid>)> {
    let prepared = Prepared::new(plan)?;
    let signal = plan.command.parent_death_signal;
    if signal.is_some() || reaps_children()? {
        vfork::spawn(&prepared, signal).map(|(pidfd, pid)| (pidfd, Some(pid)))
    } else {
        spawn_posix(&prepared).map(|pidfd| (pidfd, None))
    }
}

/// Returns whether the kernel reaps this process's children as they end, keeping no zombie:
/// `SIGCHLD` is ignored, or its action has `SA_NOCLDWAIT`. The action is read when the start is
/// made; a thread that changes it between the two is not seen, and can make the start answer
/// `ESRCH` for a child that ran: `Processes::spawn` tells the program not to.
fn reaps_children() -> io::Result<bool> {
    let mut action = MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: no new action is given, and `action` is live and writable for the old one.
    check(unsafe { libc::sigaction(libc::SIGCHLD, ptr::null(), action.as_mut_ptr()) })?;
    // SAFETY: a successful `sigaction` filled `action`.
    let action = unsafe { action.assume_init() };
    Ok(action.sa_sigaction == libc::SIG_IGN || action.sa_flags & libc::SA_NOCLDWAIT != 0)
}

/// `pidfd_spawn(3)` with `prepared`'s file actions and attributes.
fn spawn_posix(prepared: &Prepared) -> io::Result<OwnedFd> {
    let actions = prepared.file_actions()?;
    let attrs = prepared.attributes()?;
    let mut pidfd: c_int = -1;
    // SAFETY: every pointer is live for the call: the path, argument and environment arrays are
    // `prepared`'s, null-terminated, and the actions and attributes were initialised above and
    // are destroyed only after the call.
    let err = unsafe { pidfd_spawn(&raw mut pidfd, prepared.path(), actions.as_ptr(), attrs.as_ptr(), prepared.argv(), prepared.envp()) };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err));
    }
    // SAFETY: on success `pidfd_spawn` made `pidfd`, close-on-exec, owned by no one else.
    unsafe { owned(pidfd) }
}

/// The PID behind a pidfd, in this process's namespace: `ioctl(PIDFD_GET_INFO)`, which needs no
/// `/proc` (glibc's `pidfd_getpid(3)` reads `/proc/self/fdinfo`).
pub(crate) fn pidfd_getpid(pidfd: BorrowedFd<'_>) -> io::Result<Pid> {
    let mut info = [0u8; PIDFD_INFO_SIZE];
    info[..8].copy_from_slice(&PIDFD_INFO_PID.to_ne_bytes());
    // SAFETY: `info` is a live, writable `struct pidfd_info` of the size the request number
    // states, which is all the kernel writes.
    check(unsafe { libc::ioctl(pidfd.as_raw_fd(), PIDFD_GET_INFO, info.as_mut_ptr()) })?;
    let mut pid = [0; 4];
    pid.copy_from_slice(&info[PID..PID + 4]);
    Pid::from_raw(c_int::from_ne_bytes(pid)).ok_or_else(|| io::Error::from_raw_os_error(libc::ESRCH))
}

/// `pipe2(2)`, close-on-exec: the read end, then the write end.
pub(crate) fn pipe2() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds: [c_int; 2] = [-1, -1];
    // SAFETY: `fds` is live and holds the two `int`s the call writes.
    check(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
    // SAFETY: the call made both descriptors, owned by no one else.
    let read = unsafe { owned(fds[0]) }?;
    // SAFETY: as above.
    let write = unsafe { owned(fds[1]) }?;
    Ok((read, write))
}

/// The offsets of `siginfo_t`'s fields a `waitid` fills for a child, the same on x86-64 and
/// AArch64: `si_code`, then the union's `si_pid` and `si_status`.
const SI_CODE: usize = 8;
const SI_PID: usize = 16;
const SI_STATUS: usize = 24;

/// Reads the `int` at `at` of a `siginfo_t`'s bytes.
fn field(info: &[u8; 128], at: usize) -> c_int {
    let mut b = [0; 4];
    b.copy_from_slice(&info[at..at + 4]);
    c_int::from_ne_bytes(b)
}

/// `waitid(2)` of the child behind `pidfd` with `WEXITED | WNOHANG`, retried on `EINTR`:
/// `None` while it runs.
pub(crate) fn waitid(pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
    waitid_with(pidfd, libc::WEXITED | libc::WNOHANG)
}

/// `waitid(2)` of a child known to have ended, waiting for the kernel to finish its exit.
fn reap_ended(pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
    waitid_with(pidfd, libc::WEXITED)
}

/// `waitid(2)` of the child behind `pidfd` with `options`, retried on `EINTR`.
fn waitid_with(pidfd: BorrowedFd<'_>, options: c_int) -> io::Result<Option<ExitStatus>> {
    let mut info = [0u8; 128];
    loop {
        // SAFETY: `info` is 128 bytes, a whole `siginfo_t`, live and writable; no usage record.
        let r = unsafe { libc::syscall(libc::SYS_waitid, libc::P_PIDFD, c_long::from(pidfd.as_raw_fd()), info.as_mut_ptr(), options, 0) };
        match r {
            0 => break,
            _ => {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
    if field(&info, SI_PID) == 0 {
        return Ok(None);
    }
    let status = field(&info, SI_STATUS);
    Ok(Some(match field(&info, SI_CODE) {
        libc::CLD_EXITED => ExitStatus::Exited(status.to_ne_bytes()[0]),
        _ => ExitStatus::Signalled(Signal::from_raw(status)),
    }))
}

/// `PIDFD_INFO_PID`: the PIDs, which the kernel fills whatever is asked.
const PIDFD_INFO_PID: u64 = 1;
/// `pid`'s offset in `struct pidfd_info`.
const PID: usize = 16;
/// `PIDFD_INFO_EXIT`: ask for, and find in the answer's mask, the exit information.
const PIDFD_INFO_EXIT: u64 = 1 << 3;
/// The first version's size of `struct pidfd_info`, which holds `exit_code`.
const PIDFD_INFO_SIZE: usize = 64;
/// `exit_code`'s offset in `struct pidfd_info`.
const EXIT_CODE: usize = 60;
/// `PIDFD_GET_INFO`: `_IOWR(0xFF, 11, struct pidfd_info)` at the first version's size.
const PIDFD_GET_INFO: libc::Ioctl = libc::_IOWR::<[u8; PIDFD_INFO_SIZE]>(0xFF, 11);

/// `ioctl(PIDFD_GET_INFO)` asking for `PIDFD_INFO_EXIT`: how the process ended, `None` while the
/// answer's mask lacks the bit (it has not been reaped yet).
pub(crate) fn pidfd_get_info(pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
    let mut info = [0u8; PIDFD_INFO_SIZE];
    info[..8].copy_from_slice(&PIDFD_INFO_EXIT.to_ne_bytes());
    // SAFETY: `info` is a live, writable `struct pidfd_info` of the size the request number
    // states, which is all the kernel writes.
    check(unsafe { libc::ioctl(pidfd.as_raw_fd(), PIDFD_GET_INFO, info.as_mut_ptr()) })?;
    let mut mask = [0; 8];
    mask.copy_from_slice(&info[..8]);
    if u64::from_ne_bytes(mask) & PIDFD_INFO_EXIT == 0 {
        return Ok(None);
    }
    let mut code = [0; 4];
    code.copy_from_slice(&info[EXIT_CODE..EXIT_CODE + 4]);
    Ok(Some(exit_status(c_int::from_ne_bytes(code))))
}

/// How a process ended, from a wait's status word.
pub(crate) fn exit_status(status: c_int) -> ExitStatus {
    if libc::WIFSIGNALED(status) {
        ExitStatus::Signalled(Signal::from_raw(libc::WTERMSIG(status)))
    } else {
        // The kernel keeps only the low byte of the code.
        ExitStatus::Exited(libc::WEXITSTATUS(status).to_ne_bytes()[0])
    }
}

/// `pidfd_send_signal(2)` of `signal` to the process behind `pidfd`, with no `siginfo`.
pub(crate) fn pidfd_send_signal(pidfd: BorrowedFd<'_>, signal: Signal) -> io::Result<()> {
    // SAFETY: no `siginfo` is passed, so the call reads no memory of the caller's.
    let r = unsafe { libc::syscall(libc::SYS_pidfd_send_signal, c_long::from(pidfd.as_raw_fd()), c_long::from(signal.raw()), 0usize, 0u32) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// `_exit(2)`: ends the process now, with no destructor and no `atexit` handler.
pub(crate) fn exit(code: u8) -> ! {
    // SAFETY: `_exit` ends the process and returns to nothing.
    unsafe { libc::_exit(c_int::from(code)) }
}

/// Puts each of `fds` at its number in `numbers`, close-on-exec, in a worker that has just
/// started: first every one clear of all the numbers (`F_DUPFD_CLOEXEC`), then each onto its
/// number (`dup3`), replacing whatever the worker had there.
pub(crate) fn place(fds: Vec<OwnedFd>, numbers: &[u32]) -> io::Result<Vec<OwnedFd>> {
    let highest = numbers.iter().copied().max().unwrap_or(2);
    let above = c_int::try_from(highest).map_err(|_| io::Error::from_raw_os_error(libc::EBADF))?.saturating_add(1);
    let mut clear = Vec::with_capacity(fds.len());
    for fd in fds {
        // SAFETY: `F_DUPFD_CLOEXEC` reads no memory.
        let raw = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, above) };
        // SAFETY: its answer is a new descriptor nobody else owns.
        clear.push(unsafe { owned(raw) }?);
    }
    let mut placed = Vec::with_capacity(clear.len());
    for (fd, &number) in clear.iter().zip(numbers) {
        let target = c_int::try_from(number).map_err(|_| io::Error::from_raw_os_error(libc::EBADF))?;
        // SAFETY: `dup3` reads no memory; a descriptor at `target` is replaced, and the new one
        // there is owned by the answer alone.
        check(unsafe { libc::dup3(fd.as_raw_fd(), target, libc::O_CLOEXEC) })?;
        // SAFETY: `dup3` made `target` a descriptor of its own, owned by no one else.
        placed.push(unsafe { owned(target) }?);
    }
    Ok(placed)
}
