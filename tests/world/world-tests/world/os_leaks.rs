//! `os.report_leak`: what `Host`'s kernel is told of a leak the program reports, and from where.

use core::{
    fmt,
    panic::{AssertUnwindSafe, Location},
};
use std::{
    io, panic,
    sync::{Arc, Mutex, PoisonError},
};

use worldports::{Reach, TypedCall, World, prelude::*};
use worldports_host::{Host, Kernel, Leaked, RawCall, SiteObserver, SystemClock};

/// A kernel that refuses every typed call it may, and keeps each leak reported to it with the
/// line of the report.
#[derive(Clone, Default)]
struct Refusing(Arc<Mutex<Vec<(u32, String)>>>);

impl Refusing {
    fn heard(&self) -> Vec<(u32, String)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl SiteObserver for Refusing {}

// SAFETY: every call is `Linux`'s; this kernel only refuses, in `enter`.
unsafe impl Kernel for Refusing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, _: &TypedCall<'_>) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[track_caller]
    fn leak(&self, resource: Leaked<'_>) {
        if let Leaked::Reported { what, why } = resource {
            let heard = (Location::caller().line(), format!("{what}: {why}"));
            self.0.lock().unwrap_or_else(PoisonError::into_inner).push(heard);
        }
    }
}

/// A protection domain of a verbs library, dropped with blocks registered in it.
struct Domain<'w, W: World>(&'w W, u32);

/// The line of [`Domain`]'s report.
const REPORT: u32 = line!() + 5;

impl<W: World> Drop for Domain<'_, W> {
    fn drop(&mut self) {
        let why: fmt::Arguments<'_> = format_args!("dropped with {} blocks registered", self.1);
        self.0.os().report_leak("ibv_pd", why);
    }
}

/// A report reaches the kernel though it refuses every call, from a drop and from a drop on an
/// unwinding thread, with the resource, the reason and the line that reported it.
#[test]
fn a_reported_leak_is_told_with_its_place_whatever_the_kernel_answers() {
    let kernel = Refusing::default();
    let w = Host::<SystemClock, Refusing>::with_kernel(kernel.clone());
    drop(Domain(&w, 2));
    let unwound = panic::catch_unwind(AssertUnwindSafe(|| {
        let _domain = Domain(&w, 3);
        panic::resume_unwind(Box::new("a drop while unwinding"));
    }));
    assert!(unwound.is_err());
    let told = |blocks: u32| (REPORT, format!("ibv_pd: dropped with {blocks} blocks registered"));
    assert_eq!(kernel.heard(), [told(2), told(3)]);
}
