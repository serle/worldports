//! The running kernel, read once per process: what `Host::checked` and `Host`'s debug backstop
//! check.
//!
//! Design: .notes/design/WORLDPORTS.md §07

use core::any::TypeId;
use std::{format, io, sync::OnceLock};

use super::{Kernel, Linux};
use crate::linux;
use worldports::{KernelTooOld, KernelVersion};

/// Returns the running kernel's version, read with `uname(2)` once per process and cached.
///
/// Under Miri, which runs no kernel, it is [`KernelVersion::REQUIRED`].
///
/// # Errors
///
/// [`KernelTooOld`] when the running kernel is older than Linux 7.0, or names no version.
pub fn running_kernel() -> Result<KernelVersion, KernelTooOld> {
    running_cached().clone()
}

/// Checks the kernel `kernel` answers for: over [`Linux`](super::Linux), the running kernel's
/// cached check; over another, its `uname`, read each time.
#[track_caller]
pub(crate) fn checked_on<K: Kernel>(kernel: &K) -> Result<KernelVersion, KernelTooOld> {
    if TypeId::of::<K>() == TypeId::of::<Linux>() {
        return running_kernel();
    }
    match kernel.uname() {
        Ok(u) => KernelVersion::check_release(&u.release),
        Err(e) => KernelVersion::check_release(&format!("(no release: uname(2) failed: {e})")),
    }
}

/// The running kernel's check, made once per process. The answer is a fact of the process, so
/// it lives in a `static` and a zero-sized world never stores it.
pub(crate) fn running_cached() -> &'static Result<KernelVersion, KernelTooOld> {
    #[cfg(test)]
    if let Some(declared) = tests::declared() {
        return declared;
    }
    static RUNNING: OnceLock<Result<KernelVersion, KernelTooOld>> = OnceLock::new();
    RUNNING.get_or_init(|| {
        if cfg!(miri) {
            return Ok(KernelVersion::REQUIRED);
        }
        match release() {
            Ok(release) => KernelVersion::check_release(&release),
            Err(e) => KernelVersion::check_release(&format!("(no release: uname(2) failed: {e})")),
        }
    })
}

/// Panics when the running kernel is older than Linux 7.0, in debug builds only: the backstop for
/// a program that skipped its startup check. One cached load after the first call.
#[inline]
#[track_caller]
pub(crate) fn backstop() {
    #[cfg(debug_assertions)]
    if let Err(e) = running_cached() {
        panic!("{e}; call `Host::checked()` at startup to refuse it with a typed error");
    }
}

/// The running kernel's release, `uname -r`.
fn release() -> io::Result<String> {
    linux::os::uname().map(|u| u.release)
}

#[cfg(test)]
mod tests;
