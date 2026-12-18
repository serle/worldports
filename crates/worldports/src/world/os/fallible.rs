//! The default every fallible `Os` call has: `ErrorKind::Unsupported`.

use std::io;

/// The error a call answers in a world that does not implement it: `ErrorKind::Unsupported`,
/// as Linux answers `ENOSYS`.
pub(crate) fn unsupported() -> io::Error {
    io::Error::from(io::ErrorKind::Unsupported)
}

/// Declares calls that can fail with the contract's default: each `fn` given ends `;` and gets a
/// body that ignores its arguments and answers [`unsupported`], so a world implements only the
/// calls its programs reach (one rule, written once, instead of a body per call).
macro_rules! fallible {
    () => {};
    ($(#[$attr:meta])* fn $name:ident $(<$($g:ident $(: $b:path)?),*>)? (&self $(, $arg:ident: $ty:ty)* $(,)?) -> $ret:ty; $($rest:tt)*) => {
        $(#[$attr])*
        fn $name $(<$($g $(: $b)?),*>)? (&self $(, $arg: $ty)*) -> $ret {
            let _ = ($($arg,)*);
            Err(unsupported())
        }
        fallible!($($rest)*);
    };
    ($(#[$attr:meta])* unsafe fn $name:ident $(<$($g:ident $(: $b:path)?),*>)? (&self $(, $arg:ident: $ty:ty)* $(,)?) -> $ret:ty; $($rest:tt)*) => {
        $(#[$attr])*
        unsafe fn $name $(<$($g $(: $b)?),*>)? (&self $(, $arg: $ty)*) -> $ret {
            let _ = ($($arg,)*);
            Err(unsupported())
        }
        fallible!($($rest)*);
    };
}

pub(crate) use fallible;
