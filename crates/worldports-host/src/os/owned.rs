//! Handing a descriptor to code that takes an `OwnedFd`: a C library, a device's import call,
//! std. `Host`'s resources give the descriptor up; a world whose descriptors are not real refuses
//! and gives the resource back.
//!
//! Design: .notes/design/WORLDPORTS.md §01b

use core::fmt;
use std::{fs::File, os::fd::OwnedFd};

use thiserror::Error;

/// A resource that converts into the real `OwnedFd` it holds: `fd.into_owned_fd()`.
///
/// On [`Host`](struct@crate::Host) the conversion is the descriptor itself, so code that needs
/// an `OwnedFd` (a Vulkan memory import, an `IOMMU_IOAS_MAP` of a file, std's `File::from`) takes
/// it. The contract has no such conversion, so code generic over a world states it as a bound,
/// `where FdOf<W>: IntoOwnedFd`. A simulator that implements it refuses with [`IntoOwnedFdError`]
/// and gives the resource back, since it journals the close and counts the descriptor at its end.
///
/// ```
/// use std::os::fd::OwnedFd;
///
/// use worldports::{FdOf, MemfdFlags, prelude::*};
/// use worldports_host::{Host, IntoOwnedFd};
///
/// // A device import takes the descriptor; a world that refuses keeps its own.
/// fn import<W: World>(w: &W) -> Option<OwnedFd>
/// where
///     FdOf<W>: IntoOwnedFd,
/// {
///     let fd = w.os().memfd_create(c"import", MemfdFlags::CLOEXEC).ok()?;
///     fd.into_owned_fd().ok()
/// }
///
/// assert!(import(&Host).is_some());
/// ```
pub trait IntoOwnedFd: Sized {
    /// Gives up the descriptor as an `OwnedFd`, which then closes it when dropped.
    ///
    /// # Errors
    ///
    /// [`IntoOwnedFdError`] from a world whose descriptor cannot leave it, holding `self`.
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>>;
}

impl IntoOwnedFd for File {
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>> {
        Ok(self.into())
    }
}

/// A world's refusal of [`IntoOwnedFd::into_owned_fd`]: the resource, given back.
/// [`into_inner`](Self::into_inner) takes it back.
#[derive(Error)]
#[error("this world's descriptor cannot leave the world as an OwnedFd")]
pub struct IntoOwnedFdError<F> {
    resource: F,
}

impl<F> IntoOwnedFdError<F> {
    /// Returns the refusal, holding `resource`.
    #[must_use]
    pub const fn new(resource: F) -> Self {
        Self { resource }
    }

    /// Returns the resource the conversion was refused for.
    pub fn into_inner(self) -> F {
        self.resource
    }
}

impl<F> fmt::Debug for IntoOwnedFdError<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntoOwnedFdError").finish_non_exhaustive()
    }
}
