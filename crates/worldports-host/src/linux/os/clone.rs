//! A memory-sharing helper: `clone(2)` with `CLONE_VM` on a stack the caller owns, and the `__WALL`
//! wait that reaps it.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{
    ffi::{c_int, c_void},
    num::NonZeroI32,
};
use std::io;

use super::check;
use worldports::{CloneVm, ClonedExit, ClonedPid, Signal};

/// `clone(2)` of `body(arg)` on the stack whose highest address is `top`, sharing the caller's
/// memory (`CLONE_VM`) and what `flags` add.
///
/// # Safety
///
/// As [`Os::clone_vm`](crate::Os::clone_vm): `top` is the end of a writable run the caller owns
/// and no one else uses until the helper has been waited for, and `body` is sound to run there on
/// `arg` while sharing the caller's memory.
pub(crate) unsafe fn clone_vm(body: extern "C" fn(*mut c_void) -> c_int, top: *mut u8, arg: *mut c_void, flags: CloneVm) -> io::Result<ClonedPid> {
    let bits = c_int::try_from(flags.bits() & CloneVm::ALLOWED).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))? | libc::CLONE_VM;
    // The ABI wants the stack's top 16-byte aligned; rounding down stays inside the run.
    let top = top.wrapping_sub(top.addr() % 16);
    // SAFETY: the helper runs `body(arg)` on the run below `top`, which the caller owns and leaves
    // to the helper, and `body` is sound there (this fn's `# Safety`); the flags are `CLONE_VM` and
    // the masked ones, none of which the caller's memory model forbids.
    let pid = check(unsafe { libc::clone(body, top.cast(), bits, arg) })?;
    NonZeroI32::new(pid).map(ClonedPid::new).ok_or_else(|| io::Error::from_raw_os_error(libc::ECHILD))
}

/// `waitpid(2)` of the helper `pid` with `__WALL`, retried on `EINTR`.
pub(crate) fn waitpid_wall(pid: &ClonedPid) -> io::Result<ClonedExit> {
    let mut status: c_int = 0;
    loop {
        // SAFETY: `status` is live and writable; `pid` names a helper this process made.
        match check(unsafe { libc::waitpid(pid.raw(), &raw mut status, libc::__WALL) }) {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(if libc::WIFSIGNALED(status) {
        ClonedExit::Signalled(Signal::from_raw(libc::WTERMSIG(status)))
    } else {
        ClonedExit::Exited(libc::WEXITSTATUS(status))
    })
}
