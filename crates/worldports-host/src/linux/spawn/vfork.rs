//! The written-out start of a command: `clone(2)` with `CLONE_PIDFD | CLONE_VM | CLONE_VFORK`,
//! the child setting its parent-death signal, if it has one, itself before `execve`. `clone`
//! answers the child's PID, which a pidfd no longer does once the child is reaped.
//!
//! The child shares the parent's memory until `execve`, so it makes system calls only, through
//! glibc's `syscall(3)`, on a stack of its own, and allocates nothing. Those calls write `errno`
//! in the parent thread's TLS, which the child shares (there is no `CLONE_SETTLS`): harmless,
//! since the parent reads no `errno` after a start that succeeded, and both are
//! async-signal-safe. The parent blocks every signal around the clone, glibc's internal ones
//! included, so the child starts with all of them blocked and no handler of the program's can run
//! in it.

use core::{
    ffi::{c_char, c_int, c_long, c_uint, c_void},
    ptr, slice,
    sync::atomic::{AtomicI32, Ordering},
};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
};

use super::{Prepared, reap_ended};
use crate::linux::{
    os::{check, owned, page_size},
    signal::Blocked,
};
use worldports::{Pid, Signal};

/// The child's stack: raw system calls in a few frames need far less.
const STACK: usize = 64 * 1024;

/// What the child reads, by raw pointer, from the parent's suspended frame.
struct ChildPlan {
    path: *const c_char,
    argv: *const *const c_char,
    envp: *const *const c_char,
    cwd: *const c_char,
    moves: *const [c_int; 2],
    moves_len: usize,
    gaps: *const [c_int; 2],
    gaps_len: usize,
    close_from: c_int,
    group: Option<libc::pid_t>,
    /// The parent-death signal, 0 for none.
    signal: c_int,
    parent: libc::pid_t,
    /// The error that ended the child before `execve` ran the program, 0 if none.
    error: AtomicI32,
}

/// A raw system call's answer: `Err` with the thread's `errno` when it failed.
fn sys(r: c_long) -> Result<c_long, c_int> {
    if r < 0 { Err(io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)) } else { Ok(r) }
}

/// Runs in the child, on its own stack, sharing the parent's memory: resets every disposition,
/// sets the parent-death signal if there is one (raising it if the parent has already gone), places the
/// descriptors, the directory and the group, empties the mask, and runs the program. A failure
/// is stored in the plan and the child ends with 127.
extern "C" fn child(arg: *mut c_void) -> c_int {
    // SAFETY: `arg` is the parent's live `ChildPlan`; the parent is suspended until this child
    // calls `execve` or exits (`CLONE_VFORK`), so the plan outlives every read here.
    let plan = unsafe { &*arg.cast::<ChildPlan>() };
    let err = setup(plan).err().unwrap_or(libc::EIO);
    plan.error.store(err, Ordering::Relaxed);
    // SAFETY: `exit_group` ends this child; it reads no memory.
    unsafe {
        libc::syscall(libc::SYS_exit_group, 127);
    }
    127
}

/// The child's steps, in the order that keeps every handler of the parent's out of it. Answers
/// only on failure: `execve` does not return when it runs the program.
fn setup(plan: &ChildPlan) -> Result<(), c_int> {
    let default = [0u64; 4];
    for n in 1..=64 {
        if n == libc::SIGKILL || n == libc::SIGSTOP {
            continue;
        }
        // SAFETY: `default` is a zeroed kernel `sigaction` (`SIG_DFL`, no flags, empty mask),
        // live and as long as the largest layout reads; no old action is asked for.
        sys(unsafe { libc::syscall(libc::SYS_rt_sigaction, c_long::from(n), default.as_ptr(), ptr::null::<u8>(), 8usize) })?;
    }
    if plan.signal != 0 {
        // SAFETY: `prctl(PR_SET_PDEATHSIG)` reads no memory.
        sys(unsafe {
            libc::syscall(
                libc::SYS_prctl,
                c_long::from(libc::PR_SET_PDEATHSIG),
                c_long::from(plan.signal),
                c_long::from(0),
                c_long::from(0),
                c_long::from(0),
            )
        })?;
        // SAFETY: `getppid` reads no memory.
        let parent = sys(unsafe { libc::syscall(libc::SYS_getppid) })?;
        if parent != c_long::from(plan.parent) {
            // The parent died before the signal was set, so the kernel will never send it: raise
            // it here, where it waits, blocked, until the mask empties just before `execve`.
            // SAFETY: `getpid` reads no memory; libc's cached ID would be the parent's.
            let pid = unsafe { libc::syscall(libc::SYS_getpid) };
            // SAFETY: `gettid` reads no memory.
            let tid = unsafe { libc::syscall(libc::SYS_gettid) };
            // SAFETY: `tgkill` reads no memory.
            sys(unsafe { libc::syscall(libc::SYS_tgkill, pid, tid, c_long::from(plan.signal)) })?;
        }
    }
    // SAFETY: the parent's plan holds `moves_len` moves, live while it is suspended.
    let moves = unsafe { slice::from_raw_parts(plan.moves, plan.moves_len) };
    // SAFETY: and `gaps_len` ranges, live as long.
    let gaps = unsafe { slice::from_raw_parts(plan.gaps, plan.gaps_len) };
    for &[source, target] in moves {
        if source == target {
            // SAFETY: `fcntl(F_SETFD, 0)` reads no memory; it clears close-on-exec.
            sys(unsafe { libc::syscall(libc::SYS_fcntl, c_long::from(target), c_long::from(libc::F_SETFD), c_long::from(0)) })?;
        } else {
            // SAFETY: `dup3` reads no memory.
            sys(unsafe { libc::syscall(libc::SYS_dup3, c_long::from(source), c_long::from(target), c_long::from(0)) })?;
        }
    }
    for &[lo, hi] in gaps {
        // SAFETY: `close_range` reads no memory; numbers not open in the range are skipped.
        sys(unsafe { libc::syscall(libc::SYS_close_range, c_long::from(lo), c_long::from(hi), c_long::from(0)) })?;
    }
    // SAFETY: `close_range` reads no memory.
    sys(unsafe { libc::syscall(libc::SYS_close_range, c_long::from(plan.close_from), c_long::from(c_uint::MAX), c_long::from(0)) })?;
    if !plan.cwd.is_null() {
        // SAFETY: `cwd` is the parent's live, NUL-terminated C string.
        sys(unsafe { libc::syscall(libc::SYS_chdir, plan.cwd) })?;
    }
    if let Some(group) = plan.group {
        // SAFETY: `setpgid` reads no memory.
        sys(unsafe { libc::syscall(libc::SYS_setpgid, c_long::from(0), c_long::from(group)) })?;
    }
    let empty = 0u64;
    // SAFETY: `empty` is a live kernel signal set (8 bytes); no old mask is asked for.
    sys(unsafe { libc::syscall(libc::SYS_rt_sigprocmask, c_long::from(libc::SIG_SETMASK), &raw const empty, ptr::null::<u8>(), 8usize) })?;
    // SAFETY: the path, argument and environment arrays are the parent's, live and
    // null-terminated; `execve` returns only on failure.
    sys(unsafe { libc::syscall(libc::SYS_execve, plan.path, plan.argv, plan.envp) })?;
    Err(libc::EIO)
}

/// A mapping for the child's stack, with a guard page below it that faults on an overflow rather
/// than letting it write into the parent's memory; unmapped when dropped.
struct Stack {
    base: *mut c_void,
    len: usize,
}

impl Stack {
    fn new() -> io::Result<Self> {
        let len = STACK + page_size();
        // SAFETY: an anonymous private mapping at an address the kernel chooses touches nothing
        // of the caller's.
        let base = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_STACK,
                -1,
                0,
            )
        };
        if base == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let stack = Self { base, len };
        // SAFETY: the lowest page is this mapping's own, and nothing uses it yet.
        check(unsafe { libc::mprotect(base, page_size(), libc::PROT_NONE) })?;
        Ok(stack)
    }

    /// The stack's highest address, 16-byte aligned (the mapping is page-aligned).
    fn top(&self) -> *mut c_void {
        self.base.cast::<u8>().wrapping_add(self.len).cast()
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        // SAFETY: the mapping is this value's, and the child that used it has called `execve`
        // or exited (`CLONE_VFORK`), so nothing runs on it.
        unsafe {
            libc::munmap(self.base, self.len);
        }
    }
}

/// Starts `prepared`'s program, with `signal` as its parent-death signal if given, and answers
/// its pidfd and its PID.
pub(super) fn spawn(prepared: &Prepared, signal: Option<Signal>) -> io::Result<(OwnedFd, Pid)> {
    let plan = ChildPlan {
        path: prepared.path(),
        argv: prepared.argv(),
        envp: prepared.envp(),
        cwd: prepared.cwd().map_or(ptr::null(), |c| c.as_ptr()),
        moves: prepared.moves().as_ptr(),
        moves_len: prepared.moves().len(),
        gaps: prepared.gaps().as_ptr(),
        gaps_len: prepared.gaps().len(),
        close_from: prepared.close_from(),
        group: prepared.group(),
        signal: signal.map_or(0, Signal::raw),
        // SAFETY: `getpid` reads no memory.
        parent: unsafe { libc::getpid() },
        error: AtomicI32::new(0),
    };
    let stack = Stack::new()?;
    let mut pidfd: c_int = -1;
    let blocked = Blocked::all()?;
    // SAFETY: the child runs `child(&plan)` on `stack`, which nothing else uses; the parent's
    // thread is suspended until the child calls `execve` or exits (`CLONE_VFORK`), so `plan` and
    // `stack` outlive it, and the child touches only them and the thread's `errno`, through
    // `syscall(3)`. `pidfd` is
    // live for the pidfd the kernel writes (`CLONE_PIDFD`'s parent-TID slot). `SIGCHLD` as the
    // exit signal lets `waitid` reap a child that ends before `execve`.
    let pid = unsafe {
        libc::clone(
            child,
            stack.top(),
            libc::CLONE_VM | libc::CLONE_VFORK | libc::CLONE_PIDFD | libc::SIGCHLD,
            (&raw const plan).cast_mut().cast(),
            &raw mut pidfd,
        )
    };
    // Read before the two releases below make system calls of their own.
    let failure = io::Error::last_os_error();
    drop(blocked);
    drop(stack);
    // `clone` answers the child's PID to its parent, and -1 when it started none.
    let Some(pid) = Pid::from_raw(pid).filter(|_| pid > 0) else {
        return Err(failure);
    };
    // SAFETY: `CLONE_PIDFD` made `pidfd`, close-on-exec, owned by no one else.
    let pidfd = unsafe { owned(pidfd) }?;
    match plan.error.load(Ordering::Relaxed) {
        0 => Ok((pidfd, pid)),
        err => {
            // The child has exited 127 (the parent resumes only after that); reap it here so
            // no zombie is left behind the error.
            let _ = reap_ended(pidfd.as_fd());
            Err(io::Error::from_raw_os_error(err))
        }
    }
}
