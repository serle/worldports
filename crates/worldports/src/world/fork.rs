//! Fork detection: a guard an object keeps from its construction, which says whether the
//! process has forked since.
//!
//! Design: .notes/design/WORLDPORTS.md §05a

use core::{fmt, mem, ops::Deref};
use std::panic;

use thiserror::Error;

/// The process that made a guarded object has forked since: the caller is in a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
#[error("this object was made by the process this one was forked from")]
pub struct Forked;

/// A guard that knows whether the process that made it has forked since.
///
/// A long-lived object that owns per-process resources (a socket, a mapping, a thread) keeps one
/// from [`Os::fork_guard`](crate::Os::fork_guard) and checks it before using them: in a forked
/// child it refuses, rebuilds or skips its destructor. The guard carries what it reads, so a
/// `Drop` with no world in scope can check it. A simulator's guard reads its world's fork
/// generation, so a test reaches the after-fork branch without forking.
///
/// ```
/// use std::sync::{
///     Arc,
///     atomic::{AtomicU32, Ordering},
/// };
///
/// use worldports::{ForkGuard, Forked};
///
/// /// A guard dated to a simulated process's fork generation.
/// #[derive(Clone)]
/// struct Dated {
///     generation: Arc<AtomicU32>,
///     born: u32,
/// }
///
/// impl ForkGuard for Dated {
///     fn is_forked(&self) -> bool {
///         self.generation.load(Ordering::Acquire) != self.born
///     }
/// }
///
/// let generation = Arc::new(AtomicU32::new(0));
/// let guard = Dated { generation: Arc::clone(&generation), born: 0 };
/// assert_eq!(guard.check(), Ok(()));
/// generation.fetch_add(1, Ordering::AcqRel); // the simulator forks
/// assert_eq!(guard.check(), Err(Forked));
/// ```
#[diagnostic::on_unimplemented(message = "`{Self}` is not a fork guard: it does not implement `ForkGuard`", label = "a fork guard implements `is_forked`")]
pub trait ForkGuard: Clone + Send + Sync + 'static {
    /// Returns `true` when the process that made this guard has forked since.
    fn is_forked(&self) -> bool;

    /// Returns `Err(Forked)` when the process that made this guard has forked since.
    ///
    /// # Errors
    ///
    /// [`Forked`] in a forked child.
    #[inline]
    fn check(&self) -> Result<(), Forked> {
        if self.is_forked() { Err(Forked) } else { Ok(()) }
    }

    /// Panics, with a [`Forked`] payload, when the process that made this guard has forked since.
    ///
    /// # Panics
    ///
    /// In a forked child.
    #[inline]
    #[track_caller]
    fn assert(&self) {
        if self.is_forked() {
            panic::panic_any(Forked);
        }
    }
}

/// A value that belongs to the process that made it: after a fork, access is refused and its
/// destructor is skipped, since the child's copy stands for the parent's resources.
///
/// The guard is the world's ([`ForkGuardOf<W>`](crate::ForkGuardOf)), so a simulated fork
/// reaches both branches.
///
/// ```
/// use worldports::{ChildSafe, ForkGuard, Forked};
///
/// /// A guard that never sees a fork.
/// #[derive(Clone)]
/// struct NeverForked;
/// impl ForkGuard for NeverForked {
///     fn is_forked(&self) -> bool {
///         false
///     }
/// }
///
/// let book = ChildSafe::new(NeverForked, vec![5912.25_f64]);
/// assert_eq!(book.get().map(|b| b[0]), Ok(5912.25));
/// assert_eq!(book.into_inner(), Ok(vec![5912.25]));
/// ```
pub struct ChildSafe<T, G: ForkGuard> {
    /// `None` only while dropping or after `into_inner`.
    value: Option<T>,
    guard: G,
}

impl<T, G: ForkGuard> ChildSafe<T, G> {
    /// Returns `value`, kept for the process `guard` was made in.
    pub const fn new(guard: G, value: T) -> Self {
        Self { value: Some(value), guard }
    }

    /// Returns `true` when the process that made the value has forked since.
    #[must_use]
    pub fn is_forked(&self) -> bool {
        self.guard.is_forked()
    }

    /// Returns the value.
    ///
    /// # Errors
    ///
    /// [`Forked`] in a forked child.
    pub fn get(&self) -> Result<&T, Forked> {
        self.guard.check()?;
        Ok(self.value.as_ref().unwrap_or_else(|| unreachable!("the value is present until drop")))
    }

    /// Returns the value, mutably.
    ///
    /// # Errors
    ///
    /// [`Forked`] in a forked child.
    pub fn get_mut(&mut self) -> Result<&mut T, Forked> {
        self.guard.check()?;
        Ok(self.value.as_mut().unwrap_or_else(|| unreachable!("the value is present until drop")))
    }

    /// Returns the value, owned.
    ///
    /// # Errors
    ///
    /// [`Forked`] in a forked child; the value is forgotten, not dropped.
    pub fn into_inner(mut self) -> Result<T, Forked> {
        self.guard.check()?;
        Ok(self.value.take().unwrap_or_else(|| unreachable!("the value is present until drop")))
    }
}

/// Reads the value, checked.
///
/// # Panics
///
/// In a forked child, with a [`Forked`] payload.
impl<T, G: ForkGuard> Deref for ChildSafe<T, G> {
    type Target = T;

    #[track_caller]
    fn deref(&self) -> &T {
        self.guard.assert();
        self.value.as_ref().unwrap_or_else(|| unreachable!("the value is present until drop"))
    }
}

impl<T, G: ForkGuard> Drop for ChildSafe<T, G> {
    fn drop(&mut self) {
        if self.guard.is_forked() {
            // The child's copy stands for the parent's resources: dropping it would close or
            // free them under the parent.
            mem::forget(self.value.take());
        }
    }
}

impl<T: fmt::Debug, G: ForkGuard> fmt::Debug for ChildSafe<T, G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.guard.is_forked() {
            f.debug_struct("ChildSafe").field("value", &Forked).finish()
        } else {
            f.debug_struct("ChildSafe").field("value", &self.value).finish()
        }
    }
}
