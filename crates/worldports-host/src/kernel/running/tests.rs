//! Unit tests of the kernel check on a kernel the test declares, through a seam that replaces the
//! running kernel's cached check for the calling thread.

use core::cell::Cell;
#[cfg(debug_assertions)]
use std::panic::{self, AssertUnwindSafe};
use std::{io, sync::LazyLock};

use worldports::{DeviceFloor, GetrandomFlags, KernelTooOld, KernelVersion, Reach, World};

use crate::{Host, Kernel, RawCall, SiteObserver, StartupError, parts, running_kernel};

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

impl SiteObserver for Unseeded {}

// SAFETY: every method but `getrandom` is `Linux`'s default, the real call.
unsafe impl Kernel for Unseeded {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn getrandom(&self, _buf: &mut [u8], _flags: GetrandomFlags) -> io::Result<usize> {
        Err(io::Error::from_raw_os_error(libc::EAGAIN))
    }
}

#[test]
#[cfg_attr(miri, ignore = "the check is skipped under Miri")]
fn an_unseeded_generator_is_refused_at_startup_each_time_it_is_asked() {
    for _ in 0..2 {
        assert_eq!(Host::checked_with(Unseeded).map(drop), Err(StartupError::RandomUnseeded));
    }
    assert!(Host::checked().is_ok(), "the machine's generator is seeded");
}

thread_local! {
    /// The release a test declares for the calling thread's kernels other than `Linux`.
    static RELEASE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// The release the calling thread's test declared for a kernel other than `Linux`.
pub(super) fn declared_release() -> Option<&'static str> {
    RELEASE.get()
}

#[test]
fn a_device_floor_admits_its_own_kernel_and_refuses_an_older_one() {
    RELEASE.set(Some("6.8.0-1012-bluefield"));
    let w = Host::checked_on(DeviceFloor::BLUEFIELD).expect("on the floor");
    assert_eq!(w.kernel().floor(), KernelVersion::new(6, 8));
    assert_eq!(World::check_kernel(&w), Ok(()));
    RELEASE.set(Some("6.7.12"));
    let refused = Host::checked_on(DeviceFloor::BLUEFIELD).map(drop).unwrap_err();
    assert_eq!((refused.found(), refused.required()), ("6.7.12", KernelVersion::new(6, 8)));
    RELEASE.set(None);
    assert_eq!(size_of_val(&w), 24, "the floor: its name and version");
}
