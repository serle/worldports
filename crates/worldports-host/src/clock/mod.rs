//! The clocks `Host` and `Parts` read: `SystemClock`, `ManualClock`, `TokioClock`, and the
//! `ProcessClock` a zero-sized `Host` lends.
//!
//! Design: .notes/design/WORLDPORTS.md §05

mod manual;
mod system;
#[cfg(feature = "tokio")]
mod tokio;

#[cfg(feature = "tokio")]
pub use self::tokio::TokioClock;
pub use self::{manual::ManualClock, system::SystemClock};
use worldports::Spawn;

/// A clock with one instance per process, which the zero-sized [`Host`](struct@crate::Host) lends
/// without storing it.
///
/// [`SystemClock`] is the process clock `Host` reads by default. A clock a test moves by hand
/// is not a process clock: it is composed into a world with `parts!`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a process clock: compose it with `parts! {{ clock: .. }}`",
    label = "`Host` reads a process clock, which it never stores",
    note = "a clock a test moves by hand goes into a world through `parts!`, which stores it"
)]
pub trait ProcessClock: Spawn {
    /// Returns the process's one instance of this clock.
    fn process() -> &'static Self;
}

#[cfg(test)]
mod tests;
