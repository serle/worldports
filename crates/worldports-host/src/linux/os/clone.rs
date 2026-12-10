//! A memory-sharing helper: `clone(2)` with `CLONE_VM` on a stack the caller owns, and the `__WALL`
//! look that reaps it.

use core::{
    ffi::{c_int, c_void},
    ptr,
};
use std::io;

use super::check;
use crate::linux::signal::Blocked;
use worldports::{CloneVm, ExitStatus, Pid, Signal};

/// `clone(2)` of `body(arg)` on the stack whose highest address is `top`, sharing the caller's
/// memory (`CLONE_VM`) and what `flags` add.
///
/// The caller's thread blocks every signal around the clone, so the helper starts with all of
/// them blocked and never unblocks: no handler of the program's can run on the memory it shares,
/// the signal table's above all, and `SIGKILL` still ends it.
///
/// # Safety
///
/// As [`Os::clone_vm`](crate::Os::clone_vm): `top` is the end of a writable run the caller owns
/// and no one else uses until the helper has been waited for, and `body` is sound to run there on
/// `arg` while sharing the caller's memory.
pub(crate) unsafe fn clone_vm(body: extern "C" fn(*mut c_void) -> c_int, top: *mut u8, arg: *mut c_void, flags: CloneVm) -> io::Result<Pid> {
    let bits = c_int::try_from(flags.bits() & CloneVm::ALLOWED).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))? | libc::CLONE_VM;
    // The ABI wants the stack's top 16-byte aligned; rounding down stays inside the run.
    let top = top.wrapping_sub(top.addr() % 16);
    let _blocked = Blocked::all()?;
    // SAFETY: the helper runs `body(arg)` on the run below `top`, which the caller owns and leaves
    // to the helper, and `body` is sound there (this fn's `# Safety`); the flags are `CLONE_VM` and
    // the masked ones, none of which the caller's memory model forbids.
    let pid = check(unsafe { libc::clone(body, top.cast(), bits, arg) })?;
    Pid::from_raw(pid).ok_or_else(|| io::Error::from_raw_os_error(libc::ECHILD))
}

/// `wait4(2)` of the helper `pid` with `__WALL | WNOHANG`, retried on `EINTR`: `None` while it runs.
pub(crate) fn wait4(pid: Pid) -> io::Result<Option<ExitStatus>> {
    let mut status: c_int = 0;
    let reaped = loop {
        // SAFETY: `status` is live and writable, and no usage record is asked for.
        match check(unsafe { libc::wait4(pid.as_raw(), &raw mut status, libc::__WALL | libc::WNOHANG, ptr::null_mut()) }) {
            Ok(n) => break n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    };
    Ok((reaped != 0).then(|| exit_status(status)))
}

/// How a process ended, from a wait's status word.
fn exit_status(status: c_int) -> ExitStatus {
    if libc::WIFSIGNALED(status) {
        ExitStatus::Signalled(Signal::from_raw(libc::WTERMSIG(status)))
    } else {
        // The kernel keeps only the low byte of the code.
        ExitStatus::Exited(u8::try_from(libc::WEXITSTATUS(status) & 0xff).unwrap_or(u8::MAX))
    }
}
