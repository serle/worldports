//! The world: every door from a program to the outside, as one value `W: World`.
//!
//! The module is private: its items are reached through the crate root only.
//!
//! ```compile_fail,E0603
//! use worldports::world::World;
//! ```
//!
//! Design: .notes/design/WORLDPORTS.md §02, §03

mod env;
mod fs;
mod host;
mod parts;

pub use self::{
    env::{Env, StdEnv},
    fs::{DirEntry, FileId, FileKind, Fs, Metadata, StdFs},
    host::Host,
    parts::Parts,
};
use crate::{Clock, ClockSpawn, KernelTooOld, KernelVersion};

/// Everything outside a program's own memory that it touches, as one value: the clock, the
/// files and the environment.
///
/// A program stores one `w: W` at its root, with the production world as the default, and reaches
/// the outside only through it: `w.clock().now()`, `w.fs().read(path)`, `w.env().var(key)`.
/// Types below the root take `w: &impl World` per call, and a thread that outlives a call takes
/// `w.clone()`.
///
/// ```
/// use worldports::{Env, Host, World};
///
/// /// Reads which SPX feed a desk subscribes to.
/// struct Desk<W: World = Host> {
///     w: W,
/// }
///
/// impl Desk {
///     /// Returns a desk in the real world.
///     fn new() -> Self {
///         Self { w: Host }
///     }
/// }
///
/// impl<W: World> Desk<W> {
///     fn feed(&self) -> String {
///         self.w.env().var("SPX_FEED").unwrap_or_else(|| "spx-top-of-book".to_owned())
///     }
/// }
///
/// // Production names `Desk` and never a world; on `Host` the read is `std::env::var`.
/// let desk = Desk::new();
/// assert_eq!(desk.feed(), std::env::var("SPX_FEED").unwrap_or_else(|_| "spx-top-of-book".to_owned()));
/// ```
///
/// [`Host`](struct@Host) is the production world, and [`Parts`] composes one from parts, `Host`'s by default.
/// The trait is open: any crate may implement it, and every part, for a world of its own.
///
/// Each part is its own handle (`Clone + Send + Sync`): `Host`'s parts are zero-sized, and a
/// world that keeps state shares it behind an `Arc`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a world: it does not implement `World`",
    label = "a world names its clock, files and environment",
    note = "`Host` is the production world; `parts! {{ .. }}` composes one from parts"
)]
pub trait World: Clone + Send + Sync + 'static {
    /// The clock: reading time, sleeping, starting threads.
    type Clock: Clock + ClockSpawn;
    /// The files: everything named by a path.
    type Fs: Fs;
    /// The environment variables.
    type Env: Env;

    /// Returns the clock, owned: clones share one timeline, so `let c = w.clock();` keeps it
    /// across an `await` or moves it into a thread.
    fn clock(&self) -> Self::Clock;

    /// Returns the files.
    fn fs(&self) -> &Self::Fs;

    /// Returns the environment.
    fn env(&self) -> &Self::Env;

    /// Checks that the running kernel is Linux 7.0 or later, read once per process.
    ///
    /// A program calls it, or [`Host::checked`], once at startup to refuse an older kernel with a
    /// typed error. A world that declares a kernel of its own overrides it to check that one too,
    /// with [`KernelVersion::check_release`].
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`] when the kernel is older than Linux 7.0, or names no version.
    fn check_kernel(&self) -> Result<(), KernelTooOld> {
        KernelVersion::running().map(drop)
    }
}

#[cfg(test)]
mod tests;
