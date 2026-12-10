//! The running kernel, read once per process: what `Host::checked` and `Host`'s debug backstop
//! check.

use core::{
    any::TypeId,
    sync::atomic::{AtomicBool, Ordering},
};
use std::{format, io, sync::OnceLock};

use super::{Kernel, Linux};
use crate::linux;
use thiserror::Error;
use worldports::{GetrandomFlags, KernelTooOld, KernelVersion};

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

/// Checks the kernel `kernel` answers for against its floor: over [`Linux`](super::Linux), the
/// running kernel's cached check; over another, its `uname`, read each time.
#[track_caller]
pub(crate) fn check_of<K: Kernel>(kernel: &K) -> Result<KernelVersion, KernelTooOld> {
    if TypeId::of::<K>() == TypeId::of::<Linux>() {
        return running_kernel();
    }
    #[cfg(test)]
    if let Some(release) = tests::declared_release() {
        return KernelVersion::check_release_against(release, kernel.floor());
    }
    match kernel.uname() {
        Ok(u) => KernelVersion::check_release_against(&u.release, kernel.floor()),
        Err(e) => KernelVersion::check_release_against(&format!("(no release: uname(2) failed: {e})"), kernel.floor()),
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

/// Why `Host` refuses the machine at startup: [`Host::checked`](crate::Host::checked) and
/// [`Host::checked_with`](crate::Host::checked_with).
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StartupError {
    /// The kernel is older than Linux 7.0, or names no version.
    #[error(transparent)]
    KernelTooOld(#[from] KernelTooOld),
    /// The kernel's random generator is not yet seeded: `getrandom(GRND_NONBLOCK)` answers
    /// `EAGAIN`, so every `random.fill` would fail until it is.
    #[error("the kernel's random generator is not yet seeded (getrandom with GRND_NONBLOCK answered EAGAIN)")]
    RandomUnseeded,
}

/// Checks that `kernel`'s random generator is seeded: over [`Linux`], asked until it first answers
/// seeded, which is then kept (a generator never becomes unseeded); over another, each time. A
/// kernel that refuses the call (a test's) is not refused for it.
pub(crate) fn seeded_on<K: Kernel>(kernel: &K) -> Result<(), StartupError> {
    let ask = || match kernel.getrandom(&mut [], GetrandomFlags::NONBLOCK) {
        Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => Err(StartupError::RandomUnseeded),
        _ => Ok(()),
    };
    if cfg!(miri) {
        return Ok(());
    }
    if TypeId::of::<K>() == TypeId::of::<Linux>() {
        static SEEDED: AtomicBool = AtomicBool::new(false);
        if SEEDED.load(Ordering::Relaxed) {
            return Ok(());
        }
        ask()?;
        SEEDED.store(true, Ordering::Relaxed);
        return Ok(());
    }
    ask()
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
