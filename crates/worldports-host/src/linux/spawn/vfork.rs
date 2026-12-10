//! The written-out start of a command with a parent-death signal: `clone(2)` with
//! `CLONE_PIDFD | CLONE_VM | CLONE_VFORK`, the child setting the signal itself before `execve`.
//!
//! The child shares the parent's memory until `execve`, so it makes raw system calls only, on a
//! stack of its own, and allocates nothing. The parent blocks every signal around the clone, so
//! the child starts with all of them blocked and no handler of the program's can run in it.

use core::{
    ffi::{c_char, c_int, c_long, c_uint, c_void},
    mem::MaybeUninit,
    ptr, slice,
    sync::atomic::{AtomicI32, Ordering},
};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
};

use super::{Prepared, reap_ended};
use crate::linux::os::owned;
use worldports::Signal;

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
    closes: *const c_int,
    closes_len: usize,
    close_from: c_int,
    group: Option<libc::pid_t>,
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
/// sets the parent-death signal (raising it if the parent has already gone), places the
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
    // SAFETY: `prctl(PR_SET_PDEATHSIG)` reads no memory.
    sys(unsafe { libc::syscall(libc::SYS_prctl, c_long::from(libc::PR_SET_PDEATHSIG), c_long::from(plan.signal), 0, 0, 0) })?;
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
    // SAFETY: the parent's plan holds `moves_len` moves, live while it is suspended.
    let moves = unsafe { slice::from_raw_parts(plan.moves, plan.moves_len) };
    // SAFETY: and `closes_len` numbers, live as long.
    let closes = unsafe { slice::from_raw_parts(plan.closes, plan.closes_len) };
    for &[source, target] in moves {
        if source == target {
            // SAFETY: `fcntl(F_SETFD, 0)` reads no memory; it clears close-on-exec.
            sys(unsafe { libc::syscall(libc::SYS_fcntl, c_long::from(target), c_long::from(libc::F_SETFD), 0) })?;
        } else {
            // SAFETY: `dup3` reads no memory.
            sys(unsafe { libc::syscall(libc::SYS_dup3, c_long::from(source), c_long::from(target), 0) })?;
        }
    }
    for &n in closes {
        // SAFETY: `close` reads no memory; a number not open answers `EBADF`, which is fine.
        let _ = unsafe { libc::syscall(libc::SYS_close, c_long::from(n)) };
    }
    // SAFETY: `close_range` reads no memory.
    sys(unsafe { libc::syscall(libc::SYS_close_range, c_long::from(plan.close_from), c_long::from(c_uint::MAX), 0) })?;
    if !plan.cwd.is_null() {
        // SAFETY: `cwd` is the parent's live, NUL-terminated C string.
        sys(unsafe { libc::syscall(libc::SYS_chdir, plan.cwd) })?;
    }
    if let Some(group) = plan.group {
        // SAFETY: `setpgid` reads no memory.
        sys(unsafe { libc::syscall(libc::SYS_setpgid, 0, c_long::from(group)) })?;
    }
    let empty = 0u64;
    // SAFETY: `empty` is a live kernel signal set (8 bytes); no old mask is asked for.
    sys(unsafe { libc::syscall(libc::SYS_rt_sigprocmask, c_long::from(libc::SIG_SETMASK), &raw const empty, ptr::null::<u8>(), 8usize) })?;
    // SAFETY: the path, argument and environment arrays are the parent's, live and
    // null-terminated; `execve` returns only on failure.
    sys(unsafe { libc::syscall(libc::SYS_execve, plan.path, plan.argv, plan.envp) })?;
    Err(libc::EIO)
}

/// A mapping for the child's stack, unmapped when dropped.
struct Stack(*mut c_void);

impl Stack {
    fn new() -> io::Result<Self> {
        // SAFETY: an anonymous private mapping at an address the kernel chooses touches nothing
        // of the caller's.
        let p = unsafe {
            libc::mmap(
                ptr::null_mut(),
                STACK,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_STACK,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED { Err(io::Error::last_os_error()) } else { Ok(Self(p)) }
    }

    /// The stack's highest address, 16-byte aligned (the mapping is page-aligned).
    fn top(&self) -> *mut c_void {
        self.0.cast::<u8>().wrapping_add(STACK).cast()
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        // SAFETY: the mapping is this value's, and the child that used it has called `execve`
        // or exited (`CLONE_VFORK`), so nothing runs on it.
        unsafe {
            libc::munmap(self.0, STACK);
        }
    }
}

/// The calling thread's signal mask, every signal blocked until dropped, then restored.
struct Blocked(MaybeUninit<libc::sigset_t>);

impl Blocked {
    fn all() -> io::Result<Self> {
        let mut all = MaybeUninit::<libc::sigset_t>::uninit();
        let mut old = MaybeUninit::<libc::sigset_t>::uninit();
        // SAFETY: `all` is live and writable; the call fills it.
        unsafe {
            libc::sigfillset(all.as_mut_ptr());
        }
        // SAFETY: `all` was filled above and `old` is live and writable for the saved mask.
        let err = unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, all.as_ptr(), old.as_mut_ptr()) };
        if err == 0 { Ok(Self(old)) } else { Err(io::Error::from_raw_os_error(err)) }
    }
}

impl Drop for Blocked {
    fn drop(&mut self) {
        // SAFETY: `all` filled the saved mask; restoring it reads only that set.
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, self.0.as_ptr(), ptr::null_mut());
        }
    }
}

/// Starts `prepared`'s program with `signal` as its parent-death signal, and answers its pidfd.
pub(super) fn spawn(prepared: &Prepared, signal: Signal) -> io::Result<OwnedFd> {
    let plan = ChildPlan {
        path: prepared.path(),
        argv: prepared.argv(),
        envp: prepared.envp(),
        cwd: prepared.cwd().map_or(ptr::null(), |c| c.as_ptr()),
        moves: prepared.moves().as_ptr(),
        moves_len: prepared.moves().len(),
        closes: prepared.closes().as_ptr(),
        closes_len: prepared.closes().len(),
        close_from: prepared.close_from(),
        group: prepared.group(),
        signal: signal.raw(),
        // SAFETY: `getpid` reads no memory.
        parent: unsafe { libc::getpid() },
        error: AtomicI32::new(0),
    };
    let stack = Stack::new()?;
    let mut pidfd: c_int = -1;
    let blocked = Blocked::all()?;
    // SAFETY: the child runs `child(&plan)` on `stack`, which nothing else uses; the parent's
    // thread is suspended until the child calls `execve` or exits (`CLONE_VFORK`), so `plan` and
    // `stack` outlive it, and the child touches only them, through raw system calls. `pidfd` is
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
    drop(blocked);
    drop(stack);
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `CLONE_PIDFD` made `pidfd`, close-on-exec, owned by no one else.
    let pidfd = unsafe { owned(pidfd) }?;
    match plan.error.load(Ordering::Relaxed) {
        0 => Ok(pidfd),
        err => {
            // The child has exited 127 (the parent resumes only after that); reap it here so
            // no zombie is left behind the error.
            let _ = reap_ended(pidfd.as_fd());
            Err(io::Error::from_raw_os_error(err))
        }
    }
}
