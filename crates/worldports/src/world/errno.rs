//! The thread's `errno`, for a library's own convention: read and written without `libc`.

use core::{ffi::c_int, num::NonZeroI32};
use std::io;

/// The code of a failure that has none of its own, such as null with `errno` left at 0.
///
/// It is `i32::MAX`: it can be negated, and is no `errno`. [`set_errno`] is given 0 for it by the
/// conventions here, which read it back from a 0.
pub const NO_CODE: NonZeroI32 = NonZeroI32::MAX;

/// Returns the calling thread's `errno`.
#[inline]
#[must_use]
pub fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// Sets the calling thread's `errno`.
#[inline]
#[expect(unsafe_code, reason = "std reads `errno` and cannot write it")]
pub fn set_errno(code: i32) {
    unsafe extern "C" {
        safe fn __errno_location() -> *mut c_int;
    }
    // SAFETY: the calling thread's `errno` slot, live and aligned for the thread's life.
    unsafe { *__errno_location() = code };
}

/// Returns the kernel's `errno` an error carries.
///
/// That is its own ([`io::Error::raw_os_error`]), or that of an error it wraps, a
/// [`NetlinkRefusal`](crate::NetlinkRefusal) or another `io::Error` (a world that reads a code
/// as a kind of its own keeps the kernel's error inside).
#[must_use]
pub fn errno_of(e: &io::Error) -> Option<i32> {
    e.raw_os_error().or_else(|| {
        let inner = e.get_ref()?;
        inner
            .downcast_ref::<crate::NetlinkRefusal>()
            .map(|r| r.errno)
            .or_else(|| inner.downcast_ref::<io::Error>().and_then(errno_of))
    })
}

/// The code `errno` stands for after a failure.
pub(super) fn failed() -> NonZeroI32 {
    NonZeroI32::new(errno()).unwrap_or(NO_CODE)
}

/// Writes `code` as a failing function leaves it.
pub(super) fn fail(code: NonZeroI32) {
    set_errno(if code == NO_CODE { 0 } else { code.get() });
}
