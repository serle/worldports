//! Descriptors without a kernel: how a part names an open resource in a call, a descriptor a C
//! library handed out, and the marker of a socket.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};

/// A part that names open resources in its calls, and what it reads from one.
///
/// A part that runs on a kernel reads a borrowed descriptor; an in-memory part reads an index
/// or a handle of its own. Nothing in the contract says which.
pub trait Descriptors {
    /// What this part reads from a resource named in a call.
    type Descriptor<'a>
    where
        Self: 'a;

    /// Returns what this part reads from a descriptor a C library handed out: the borrowed
    /// number, for a part over the kernel; a part that cannot use one answers a value its calls
    /// refuse with `Unsupported`.
    fn library_descriptor<'a>(fd: &'a LibraryFd<'_>) -> Self::Descriptor<'a>;
}

/// A resource part `P` can name in a call: one of its own, or one of a sibling part's.
///
/// A world states once which of its parts' resources cross to which part (a file to the system
/// calls, a memfd to the files), so code generic over a world needs no bound of its own.
///
/// ```
/// use worldports::{AsDescriptor, Descriptors, LibraryFd};
///
/// /// A part whose resources are numbered entries of its own table.
/// struct Table;
/// impl Descriptors for Table {
///     type Descriptor<'a> = usize;
///     fn library_descriptor(_: &LibraryFd<'_>) -> usize {
///         usize::MAX // no entry: the table's calls refuse it
///     }
/// }
///
/// /// An open entry of that table.
/// struct Entry(usize);
/// impl AsDescriptor<Table> for Entry {
///     fn as_descriptor(&self) -> usize {
///         self.0
///     }
/// }
///
/// assert_eq!(Entry(3).as_descriptor(), 3);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a resource `{P}` can name: it does not implement `AsDescriptor<{P}>`",
    label = "a part names only its own resources and those its world says cross to it",
    note = "a world states which resources cross between its parts in the bounds of its `World` impl"
)]
pub trait AsDescriptor<P: Descriptors + ?Sized> {
    /// Returns what `P` reads from this resource.
    fn as_descriptor(&self) -> P::Descriptor<'_>;
}

impl<P: Descriptors + ?Sized, R: AsDescriptor<P> + ?Sized> AsDescriptor<P> for &R {
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        (**self).as_descriptor()
    }
}

/// A descriptor a C library handed out (a device library's completion channel, an
/// `AF_XDP` socket), borrowed so every part of a world can name it: it is a descriptor and a socket of
/// every part.
///
/// The number enters only here, through `unsafe`: the library keeps it open, and its kind is the
/// caller's promise, which the kernel checks at each call.
///
/// The library's description keeps the flags the library set, and the waiting rule holds on it
/// all the same: a plain call passes the kernel a per-call no-wait flag (`MSG_DONTWAIT`,
/// `RWF_NOWAIT`), so it never waits on a description left blocking. The one exception is
/// `Os::eventfd_write`, for which the kernel has no such flag: on an eventfd the library left
/// blocking it waits while the count is within `n` of its maximum, 2^64 − 2; take ownership of
/// the descriptor (a world adopting it makes it non-blocking), or `poll_by` for room first. An
/// `accept` never takes it: the accepts take the part's own listeners, which the world keeps
/// non-blocking.
///
/// In a simulated world, a library the world serves from fakes hands out descriptors too, and the
/// caller borrows them with the same promise. So each is a real open descriptor of the process (a
/// kernel eventfd or socket the world made, which the world's parts know by its number), and each
/// part's [`Descriptors::library_descriptor`] maps the number back to the world's own descriptor.
/// A number the world never made is refused, never guessed at.
///
/// ```compile_fail,E0308
/// use worldports::{LibraryFd, World};
///
/// fn accept_on<W: World>(w: &W, l: &LibraryFd<'_>) {
///     let _ = w.net().tcp_accept(l); // error[E0308]: an accept takes the part's own listener
/// }
/// ```
///
/// ```
/// use std::os::fd::AsRawFd;
///
/// use worldports::LibraryFd;
///
/// let (ours, _theirs) = std::os::unix::net::UnixDatagram::pair()?;
/// // SAFETY: `ours` stays open while `channel` lives.
/// let channel = unsafe { LibraryFd::borrow_raw(ours.as_raw_fd()) };
/// assert_eq!(channel.as_raw_fd(), ours.as_raw_fd());
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct LibraryFd<'a>(BorrowedFd<'a>);

impl LibraryFd<'_> {
    /// Returns the library's descriptor `fd`, borrowed.
    ///
    /// # Safety
    ///
    /// `fd` is open, and stays open while the value lives, as `BorrowedFd::borrow_raw` requires.
    #[expect(unsafe_code, reason = "a raw number enters the world only here")]
    #[must_use]
    pub const unsafe fn borrow_raw(fd: RawFd) -> Self {
        // SAFETY: the caller keeps `fd` open for the borrow.
        Self(unsafe { BorrowedFd::borrow_raw(fd) })
    }
}

impl AsFd for LibraryFd<'_> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0
    }
}

impl AsRawFd for LibraryFd<'_> {
    #[inline]
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

impl<P: Descriptors + ?Sized> AsDescriptor<P> for LibraryFd<'_> {
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        P::library_descriptor(self)
    }
}

/// Marks a resource that is a socket of the part `P`, so `Net`'s socket calls take it: the
/// part's own sockets, a [`LibraryFd`], and a borrowed view the part checked.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a socket of `{P}`: it does not implement `AsSocket<{P}>`",
    label = "a socket call takes a socket the part made, a `LibraryFd`, or a view `socket_of` checked",
    note = "a descriptor of another kind can be checked with `net.socket_of(&fd)`"
)]
pub trait AsSocket<P: Descriptors + ?Sized>: AsDescriptor<P> {}

impl<P: Descriptors + ?Sized> AsSocket<P> for LibraryFd<'_> {}

impl<P: Descriptors + ?Sized, R: AsSocket<P> + ?Sized> AsSocket<P> for &R {}

/// Marks a resource that is a process descriptor (a pidfd) of the part `P`, so a call that
/// signals or waits on a process takes it and nothing else.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a process descriptor of `{P}`: it does not implement `AsPidfd<{P}>`",
    label = "a process call takes a pidfd or a child"
)]
pub trait AsPidfd<P: Descriptors + ?Sized>: AsDescriptor<P> {}

impl<P: Descriptors + ?Sized, R: AsPidfd<P> + ?Sized> AsPidfd<P> for &R {}
