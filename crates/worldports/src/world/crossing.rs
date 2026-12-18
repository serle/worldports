//! A world's descriptor crossing to a library and back: lending its number to a call that
//! borrows it, giving it away to a library that keeps it, and (as [`Os::adopt_fd`]) taking in
//! one a library or the caller hands over.

use core::fmt;
use std::{
    fs::File,
    io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
};

use thiserror::Error;

use super::{Fs, LibraryFd, Os, World};

/// A resource that lends the real descriptor behind it to a call that borrows the number: a
/// device library's registration of a dma-buf, a `BorrowedFd` an import call reads and does not
/// keep.
///
/// The descriptor stays the world's: the resource still closes it, so the borrow ends before
/// the resource is dropped, which the lifetime says. Lending is not a call and is told to
/// nobody; the library call the number goes to is the world call an observer sees.
///
/// A world over the kernel always lends. A simulated world lends only a resource it keeps a
/// real description for (an eventfd or socket it made for a library it serves from fakes);
/// for any other it answers `Unsupported`, since a number of its own table means nothing to
/// real code.
///
/// In a forked child the number names the same description, as every descriptor does after
/// `fork(2)`; whether the child may use it is the resource's own fork rule, not this trait's.
///
/// ```
/// use worldports::{LendFd, MemfdFlags, ShareFds, prelude::*};
///
/// /// The number a registration call reads, while the block keeps its descriptor.
/// fn number<W: ShareFds>(w: &W) -> std::io::Result<i32> {
///     use std::os::fd::AsRawFd;
///     let fd = w.os().memfd_create(c"block", MemfdFlags::CLOEXEC)?;
///     Ok(fd.lend_fd()?.as_raw_fd())
/// }
/// ```
pub trait LendFd {
    /// Lends the real descriptor.
    ///
    /// # Errors
    ///
    /// `Unsupported` from a world that has no real descriptor behind the resource.
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>>;
}

impl LendFd for File {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        Ok(self.as_fd())
    }
}

impl LendFd for LibraryFd<'_> {
    /// The library's own descriptor, lent back to it or to another library.
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        Ok(self.as_fd())
    }
}

impl<R: LendFd + ?Sized> LendFd for &R {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        (**self).lend_fd()
    }
}

/// A resource that is given away as the real `OwnedFd` it holds, to code that keeps it: a
/// device's import call that takes ownership, std.
///
/// From then on the descriptor is the taker's, and the world closes nothing. A world over the
/// kernel asks its observers first and hands it over; a simulated world refuses with
/// [`IntoOwnedFdError`] and gives the resource back, since it journals the close and counts the
/// descriptor at its end. A descriptor comes back into a world with [`Os::adopt_fd`].
///
/// ```
/// use std::os::fd::OwnedFd;
///
/// use worldports::{IntoOwnedFd, MemfdFlags, ShareFds, prelude::*};
///
/// // A device import takes the descriptor; a world that refuses keeps its own.
/// fn import<W: ShareFds>(w: &W) -> Option<OwnedFd> {
///     let fd = w.os().memfd_create(c"import", MemfdFlags::CLOEXEC).ok()?;
///     fd.into_owned_fd().ok()
/// }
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

/// A world whose descriptors and files cross to a library: each is lent ([`LendFd`]) and given
/// away ([`IntoOwnedFd`]).
///
/// The one bound a crate over a device library writes, in place of the four on the world's
/// types; every world that has them is one.
///
/// Taking a descriptor in needs no bound: [`Os::adopt_fd`] is a call of every world, which a
/// world that cannot adopt refuses.
///
/// ```
/// use worldports::{FdOf, IntoOwnedFd, LendFd, ShareFds};
///
/// fn crosses<W: ShareFds>(fd: FdOf<W>) -> bool {
///     fd.lend_fd().is_ok() && fd.into_owned_fd().is_ok()
/// }
/// ```
pub trait ShareFds: World<Os: Os<Fd: LendFd + IntoOwnedFd>, Fs: Fs<File: LendFd + IntoOwnedFd>> {}

impl<W> ShareFds for W where W: World<Os: Os<Fd: LendFd + IntoOwnedFd>, Fs: Fs<File: LendFd + IntoOwnedFd>> {}
