//! Unit tests of the kernel check on a kernel the test declares, through a seam that replaces the
//! running kernel's cached check for the calling thread.

use core::cell::Cell;
#[cfg(debug_assertions)]
use std::panic::{self, AssertUnwindSafe};
use std::sync::LazyLock;

use worldports::{KernelTooOld, KernelVersion, World};

use crate::{Host, parts, running_kernel};

thread_local! {
    /// The check a test declares for the calling thread, in place of the running kernel's.
    static DECLARED: Cell<Option<&'static Result<KernelVersion, KernelTooOld>>> = const { Cell::new(None) };
}

/// The check the calling thread's test declared, if it declared one.
pub(super) fn declared() -> Option<&'static Result<KernelVersion, KernelTooOld>> {
    DECLARED.get()
}

/// A kernel older than the floor, checked once.
static OLD: LazyLock<Result<KernelVersion, KernelTooOld>> = LazyLock::new(|| KernelVersion::check_release("6.8.0-49-generic"));

#[test]
fn an_old_kernel_is_refused_by_every_check() {
    DECLARED.set(Some(&OLD));
    let refused = running_kernel().unwrap_err();
    assert_eq!(refused.found(), "6.8.0-49-generic");
    assert_eq!(Host::checked(), Err(refused.clone().into()));
    assert_eq!(Host.check_kernel(), Err(refused.clone()));
    assert_eq!(parts! {}.check_kernel(), Err(refused));
    DECLARED.set(None);
}

#[test]
#[cfg(debug_assertions)]
fn hosts_files_panic_on_an_old_kernel_in_a_debug_build() {
    DECLARED.set(Some(&OLD));
    let panicked = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = Host.fs();
    }))
    .unwrap_err();
    DECLARED.set(None);
    let message = panicked.downcast_ref::<String>().expect("the backstop panics with a formatted message");
    assert_eq!(
        message,
        "the kernel is `6.8.0-49-generic`, and worldports needs Linux 7.0 or later; call `Host::checked()` at startup to refuse it with a typed error"
    );
}

/// A kernel whose random generator is not yet seeded: `getrandom(GRND_NONBLOCK)` answers `EAGAIN`.
#[derive(Clone, Copy, Default)]
struct Unseeded;

impl crate::SiteObserver for Unseeded {}

// SAFETY: every method but `getrandom` is `Linux`'s default, the real call.
unsafe impl crate::Kernel for Unseeded {
    fn admits_real(&self, _: crate::RawCall) -> bool {
        true
    }
    fn getrandom(&self, _buf: &mut [u8], _flags: worldports::GetrandomFlags) -> std::io::Result<usize> {
        Err(std::io::Error::from_raw_os_error(libc::EAGAIN))
    }
}

#[test]
#[cfg_attr(miri, ignore = "the check is skipped under Miri")]
fn an_unseeded_generator_is_refused_at_startup_each_time_it_is_asked() {
    for _ in 0..2 {
        assert_eq!(Host::checked_with(Unseeded).map(drop), Err(crate::StartupError::RandomUnseeded));
    }
    assert!(Host::checked().is_ok(), "the machine's generator is seeded");
}
