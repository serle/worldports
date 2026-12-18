//! The case of a leak the program reports.

use std::{
    boxed::Box,
    panic::{self, AssertUnwindSafe},
};

use super::{Breach, case::Case};
use crate::{Os, World};

/// What the case says it leaked: a world that fails a test for a leak allows these.
const WHAT: &str = "conformance probe";

/// A value that reports a leak as it drops. Nothing is leaked.
struct Reports<'w, W: World>(&'w W, u32);

impl<W: World> Drop for Reports<'_, W> {
    fn drop(&mut self) {
        self.0.os().report_leak(WHAT, format_args!("report {} of 2, of nothing leaked", self.1));
    }
}

/// Checks that a drop may report a leak, on a thread that unwinds too.
///
/// Both reports name the resource `conformance probe`, and nothing is leaked: a world that fails
/// a test for a reported leak allows that name.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn leak_reported<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("leak_reported", w.clock());
    let dropped = panic::catch_unwind(AssertUnwindSafe(|| drop(Reports(w, 1))));
    case.ensure(dropped.is_ok(), "os.report_leak", || "panicked in a drop".into())?;
    let unwound = panic::catch_unwind(AssertUnwindSafe(|| {
        let _reports = Reports(w, 2);
        panic::resume_unwind(Box::new(WHAT));
    }));
    let ours = unwound.is_err_and(|payload| payload.downcast_ref::<&str>() == Some(&WHAT));
    case.ensure(ours, "os.report_leak", || "replaced the panic its thread unwound from".into())
}
