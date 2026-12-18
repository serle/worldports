//! [`LocalOnly`]: what keeps a value on the thread that made it.

use core::marker::PhantomData;

/// A zero-sized field that keeps its holder on one thread: neither `Send` nor `Sync`.
///
/// A resource one thread owns by design holds it, so that the compiler refuses to send the
/// resource, or a future holding it, to another thread, and names `LocalOnly` as the reason:
///
/// ```compile_fail,E0277
/// use std::thread;
///
/// use worldports::LocalOnly;
///
/// /// A queue only its poller touches.
/// struct Turns {
///     next: u32,
///     local: LocalOnly,
/// }
///
/// let turns = Turns { next: 7, local: LocalOnly::new() };
/// thread::spawn(move || turns.next + size_of_val(&turns.local) as u32); // `*const LocalOnly` cannot be sent
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LocalOnly(PhantomData<*const Self>);

impl LocalOnly {
    /// Returns the marker.
    #[must_use]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}
