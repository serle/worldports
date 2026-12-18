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
/// - access it only as a [`Register`](crate::Register), through `Os::mmio_read32`,
///   `mmio_write32` and their 64-bit forms: one aligned volatile access of the register's own
///   width per call, never torn into narrower ones and never merged with a neighbour's;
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

/// A [`Mapping`] a device can be given to hold: its run stays mapped where it is, as it is, for
/// as long as the value lives.
///
/// A part's own mapping is one ([`Os::Mapping`](crate::Os::Mapping) is bounded on it). So is a **share** of one: a handle of the caller's (a counted
/// reference to a block, say) that keeps the block mapped while any share lives and frees
/// nothing of its own when dropped. A call that registers memory with a device takes any
/// `Mapped` value and keeps it ([`Net::xdp_umem_over`](crate::Net::xdp_umem_over)), so a caller
/// passes one share and keeps another, to register the same block with a second device.
///
/// # Safety
///
/// For as long as a value lives:
/// - `as_ptr()` and `len()` answer the same run, which stays mapped with the protection it has
///   and whose pages are not replaced. A value that is the mapping's one owner has this from
///   being held: every call that could break it takes the mapping. A share has it by promise:
///   no `munmap`, `mmap_fixed`, `mprotect`, `madvise` that drops pages, or guard region reaches
///   the run through any other handle to the same mapping;
/// - no Rust reference into the run is made from another handle. A holder's safe routes to the
///   bytes (an `AF_XDP` UMEM's frames) are then the only references there are;
/// - a device the run is also registered with (through another share) reads and writes the
///   pages by the rules of that device's own registration call, where its promise is made.
#[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the implementer upholds")]
pub unsafe trait Mapped: Mapping {}

/// A descriptor `Os` made (a memfd, a pidfd, a duplicate), `Os::Fd`: closed when dropped.
pub trait Fd: fmt::Debug + Send + Sync + Leak + 'static {}

/// The error [`Net::recv_fds`](crate::Net::recv_fds) answers for a message cut short: one with
/// more than `max_fds` descriptors, or more bytes than the buffer holds, or both.
///
/// `recvmsg(2)` flags the first `MSG_CTRUNC` (the kernel closed the descriptors past the room, so
/// the sender's set arrived incomplete) and the second `MSG_TRUNC` (a sequenced-packet socket
/// drops the bytes past the buffer). Either way the message is not what was sent, so it is
/// refused, and the refusal holds what did arrive, so no descriptor is dropped unseen: it is the
/// `io::Error`'s inner error,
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
#[error(
    "recvmsg: a message cut short, {bytes} bytes and {} descriptors kept{}{}",
    .fds.len(),
    if *.bytes_cut { "; its bytes cut to the buffer (MSG_TRUNC)" } else { "" },
    if *.fds_cut { "; its descriptors cut to the room given (MSG_CTRUNC)" } else { "" }
)]
#[non_exhaustive]
pub struct FdsTruncated<F: fmt::Debug> {
    /// The data bytes received into the caller's buffer.
    pub bytes: usize,
    /// The descriptors that arrived, close-on-exec.
    pub fds: Vec<F>,
    /// Whether the message's bytes were cut to the buffer (`MSG_TRUNC`).
    pub bytes_cut: bool,
    /// Whether the message's descriptors were cut to the room given (`MSG_CTRUNC`).
    pub fds_cut: bool,
}

impl<F: fmt::Debug> FdsTruncated<F> {
    /// Returns the error for a message of `bytes` bytes whose descriptors were cut to `fds`.
    #[must_use]
    pub const fn new(bytes: usize, fds: Vec<F>) -> Self {
        Self {
            bytes,
            fds,
            bytes_cut: false,
            fds_cut: true,
        }
    }

    /// Returns the error for a message whose bytes were cut to the `bytes` the buffer held, and
    /// whose descriptors `fds` arrived whole.
    #[must_use]
    pub const fn bytes_cut(bytes: usize, fds: Vec<F>) -> Self {
        Self {
            bytes,
            fds,
            bytes_cut: true,
            fds_cut: false,
        }
    }

    /// Returns the same error, with the descriptors also cut (`fds_cut`) as `cut` says.
    #[must_use]
    pub const fn with_fds_cut(mut self, cut: bool) -> Self {
        self.fds_cut = cut;
        self
    }

    /// Returns the cut with each descriptor made a `G` by `f`, in order, and the same counts.
    #[must_use]
    pub fn map<G: fmt::Debug>(self, f: impl FnMut(F) -> G) -> FdsTruncated<G> {
        FdsTruncated {
            bytes: self.bytes,
            fds: self.fds.into_iter().map(f).collect(),
            bytes_cut: self.bytes_cut,
            fds_cut: self.fds_cut,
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
