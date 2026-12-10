//! "Refused, and here is your value back": [`HandBackError`], and [`Discard`], the values whose
//! refusal may be given up in one line.

use core::{any, error::Error, fmt};
use std::io;

/// A call refused, with the value it was given handed back beside the reason.
///
/// There is no `From<HandBackError<T>> for io::Error`: `?` on a refusal would drop the value, and
/// for a claim that drop is a bug. A program reads [`HandBackError::error`] and keeps or releases
/// [`HandBackError::value`]; for a claim, [`HandBackError::into_error`] gives it up at a line a
/// debug build names.
///
/// ```
/// use std::io;
///
/// use worldports::HandBackError;
///
/// let refused = HandBackError { error: io::Error::from(io::ErrorKind::ResourceBusy), value: [0u8; 4] };
/// assert_eq!(refused.error.kind(), io::ErrorKind::ResourceBusy);
/// assert_eq!(refused.into_value(), [0; 4]);
/// ```
///
/// A value that is not a claim has no `into_error`:
///
/// ```compile_fail,E0599
/// use std::io;
///
/// use worldports::HandBackError;
///
/// let refused = HandBackError { error: io::Error::from(io::ErrorKind::ResourceBusy), value: 7u32 };
/// let _ = refused.into_error();
/// ```
pub struct HandBackError<T> {
    /// Why the call refused.
    pub error: io::Error,
    /// The value the call was given, still the caller's.
    pub value: T,
}

impl<T> HandBackError<T> {
    /// Returns the value handed back, dropping the reason.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }
}

pub(crate) mod sealed {
    /// Keeps [`super::Discard`] to the values this crate names, and gives each up.
    pub trait Sealed {
        /// Gives the value up: a claim is counted as lost, and in a debug build the caller's
        /// line is named.
        #[track_caller]
        fn give_up(self);
    }
}

/// A value a program may give up when its call is refused: a claim, or a value carrying one.
/// Sealed.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is handed back by a refusal and must not be dropped unseen",
    note = "take the value back with `into_value()` (or read `.value`) and keep or release it yourself"
)]
pub trait Discard: sealed::Sealed {}

impl<T: Discard> HandBackError<T> {
    /// Drops the value and returns the error. A claim inside is dropped with it, which panics in a
    /// debug build at the caller's line, as any dropped claim does.
    #[track_caller]
    #[must_use]
    pub fn into_error(self) -> io::Error {
        sealed::Sealed::give_up(self.value);
        self.error
    }
}

impl<T> fmt::Debug for HandBackError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandBackError").field("error", &self.error).field("value", &any::type_name::<T>()).finish()
    }
}

impl<T> fmt::Display for HandBackError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl<T> Error for HandBackError<T> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.error)
    }
}
