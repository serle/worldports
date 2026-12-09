//! Unit tests of the kernel floor on a kernel the test declares, through a seam that replaces the
//! running kernel's cached check for the calling thread.

use core::cell::Cell;
use std::{
    panic::{self, AssertUnwindSafe},
    sync::LazyLock,
};

use super::{KernelTooOld, KernelVersion};
use crate::{Host, World, parts};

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
    let refused = KernelVersion::running().unwrap_err();
    assert_eq!(refused.found(), "6.8.0-49-generic");
    assert_eq!(Host::checked(), Err(refused.clone()));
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

#[test]
fn a_release_names_its_version_only_by_digits() {
    assert_eq!(KernelVersion::of_release("+7.0"), None);
    assert_eq!(KernelVersion::of_release("7.+1"), None);
    assert_eq!(KernelVersion::of_release(".7"), None);
    assert_eq!(KernelVersion::of_release("7.1.3"), Some(KernelVersion::new(7, 1)));
    assert_eq!(KernelVersion::of_release("12.04"), Some(KernelVersion::new(12, 4)));
    let v = KernelVersion::new(7, 12);
    assert_eq!((v.major(), v.minor(), v.to_string()), (7, 12, "7.12".to_owned()));
}
