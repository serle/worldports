//! The `Os` resources: a mapping (one run of pages) and a descriptor. Each
//! is released when dropped, and can be kept for the rest of the process with `leak()`.

use core::{fmt, ops::Range};
use std::{io, vec::Vec};

use thiserror::Error;

use crate::world::Leak;

/// One `mmap`'d run of pages, `Os::Mapping`: unmapped (one `munmap` of its run) when dropped.
///
/// Every other call on it is an `Os` call taking it (`w.os().mprotect(&map, ..)`,
/// `w.os().munmap(map, ..)`), so the part stays the one door.
///
/// # Access
///
/// A mapping is raw memory, reached through [`as_ptr`](Mapping::as_ptr): it never hands out a
/// reference or a slice, and its one writer, [`zero`](Mapping::zero), is `unsafe`. An `Os` call on
/// its range may unmap the pages, make them unreadable, or replace their bytes (`munmap`,
/// `mmap_fixed`, `mprotect`, `madvise` with `DontNeed`, `madvise_guard_install`,
/// `process_madvise_discard`), so **a Rust reference into a mapping must not live across an `Os`
/// call on that range**: only raw pointers may be held across one. A caller's `unsafe` code that
/// makes a reference from `as_ptr` (`slice::from_raw_parts`) ends it before such a call.
///
/// # A device page
///
/// A mapping of a device's registers (an `mmap_file` of a PCI BAR's `resource` file, a UIO or
/// VFIO region) is not memory: a register may clear on read, toggle on write, or act on each
/// write of one value, so every access must reach it, once, as written. On such a mapping:
/// - access it only by volatile reads and writes (`ptr::read_volatile`, `ptr::write_volatile`) of
///   the register's own width, one aligned access per call, never torn into narrower ones and
///   never merged with a neighbour's;
/// - never [`zero`](Mapping::zero) it, never `madvise` or `mlock` its range, and never copy it as
///   bytes: the kernel refuses most advice on such a mapping and a lock of it has no effect (no
///   error, nothing locked), and a bulk store or copy reaches each register in an order and width
///   the device does not define.
pub trait Mapping: fmt::Debug + Send + Sync + Leak {
    /// Returns a raw pointer to the run's first byte (see [Access](Mapping#access) for what may be
    /// made from it).
    fn as_ptr(&self) -> *mut u8;
    /// Returns the run's length in bytes.
    fn len(&self) -> usize;
    /// Returns whether the run is empty (never, for a mapping a part made).
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Stores zeroes over `range` (offsets in the run): a wipe before an unmap.
    ///
    /// The store is a plain (non-atomic) write, so it is `unsafe`: a mapping is `Sync`, and the
    /// same pages can be mapped again (another mapping of the same file or memfd, another
    /// process), so taking `&mut self` would not rule out a racing access.
    ///
    /// # Safety
    ///
    /// For the duration of the call:
    /// - `range` is mapped writable: no `mprotect` to read-only or `PROT_NONE` over it, and no
    ///   guard region (`madvise_guard_install`) in it, either of which makes the store fault;
    /// - for a mapping of a file or memfd, `range` lies within the file's size (a store to a page
    ///   past its end raises `SIGBUS`), and the file carries no write seal (`F_SEAL_WRITE`);
    /// - no other thread or process reads or writes `range`, through this mapping or any other
    ///   mapping of the same pages, and no Rust reference points into it.
    ///
    /// # Panics
    ///
    /// When `range` is not inside the run.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn zero(&self, range: Range<usize>);
}

/// A descriptor `Os` made (a memfd, a pidfd, a duplicate), `Os::Fd`: closed when dropped.
pub trait Fd: fmt::Debug + Send + Sync + Leak + 'static {}

/// The error [`Net::recv_fds`](crate::Net::recv_fds) answers for a message with more than `max_fds`
/// descriptors.
///
/// `recvmsg(2)` flags it `MSG_CTRUNC`: the kernel closed the descriptors past the room, so the
/// sender's set arrived incomplete. It holds what did arrive, so nothing is dropped unseen: it is
/// the `io::Error`'s inner error,
/// `e.get_ref().and_then(|e| e.downcast_ref::<FdsTruncated<FdOf<W>>>())`, and `e.into_inner()`
/// takes the descriptors.
///
/// # A part that wraps another
///
/// The cut holds the answering part's own descriptor type, `FdsTruncated<Os::Fd>`, since that is
/// what its callers downcast to. A part whose `recv_fds` forwards to another part's makes the
/// inner cut its own with [`rewrap`](Self::rewrap), as it does the descriptors of an `Ok`;
/// forwarding the error unchanged leaves `FdsTruncated<Inner>` inside it, and every caller's
/// downcast misses it. [`conformance::fds_truncation`](crate::conformance::fds_truncation) checks
/// it.
///
/// ```
/// use std::{io, os::fd::OwnedFd};
///
/// use worldports::FdsTruncated;
///
/// /// The descriptor type of a part wrapping one whose descriptors are `OwnedFd`s.
/// #[derive(Debug)]
/// struct Mine(OwnedFd);
///
/// // What the inner part answered for a message cut to no descriptors, with 3 bytes.
/// let inner: io::Error = io::Error::other(FdsTruncated::<OwnedFd>::new(3, Vec::new()));
/// let e = FdsTruncated::rewrap(inner, Mine);
/// let cut = e.get_ref().and_then(|e| e.downcast_ref::<FdsTruncated<Mine>>()).expect("the part's own cut");
/// assert_eq!(cut.bytes, 3);
///
/// // Any other error passes unchanged.
/// let refused = FdsTruncated::rewrap(io::Error::from_raw_os_error(9), Mine);
/// assert_eq!(refused.raw_os_error(), Some(9));
/// ```
///
/// [`FdOf<W>`]: crate::FdOf
#[derive(Debug, Error)]
#[error("recvmsg: the message's descriptors were cut to the {} there was room for (MSG_CTRUNC)", .fds.len())]
#[non_exhaustive]
pub struct FdsTruncated<F: fmt::Debug> {
    /// The data bytes received into the caller's buffer.
    pub bytes: usize,
    /// The descriptors that arrived, close-on-exec.
    pub fds: Vec<F>,
}

impl<F: fmt::Debug> FdsTruncated<F> {
    /// Returns the error for a message of `bytes` bytes whose descriptors were cut to `fds`.
    #[must_use]
    pub const fn new(bytes: usize, fds: Vec<F>) -> Self {
        Self { bytes, fds }
    }

    /// Returns the cut with each descriptor made a `G` by `f`, in order, and the same byte count.
    #[must_use]
    pub fn map<G: fmt::Debug>(self, f: impl FnMut(F) -> G) -> FdsTruncated<G> {
        FdsTruncated {
            bytes: self.bytes,
            fds: self.fds.into_iter().map(f).collect(),
        }
    }
}

impl<F: fmt::Debug + Send + Sync + 'static> FdsTruncated<F> {
    /// Returns `e` with the `FdsTruncated<F>` it carries, if any, made a `FdsTruncated<G>` by
    /// [`map`](Self::map), and the same [`kind`](io::Error::kind); any other error is `e`
    /// unchanged.
    ///
    /// What a part forwarding `recv_fds` to another part answers for the inner part's error:
    /// `inner.recv_fds(..).map_err(|e| FdsTruncated::rewrap(e, Mine))`.
    #[must_use]
    pub fn rewrap<G: fmt::Debug + Send + Sync + 'static>(e: io::Error, f: impl FnMut(F) -> G) -> io::Error {
        let kind = e.kind();
        match e.downcast::<Self>() {
            Ok(cut) => io::Error::new(kind, cut.map(f)),
            Err(e) => e,
        }
    }
}
