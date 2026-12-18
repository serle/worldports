//! `LibcOs`'s resources and the range helpers its calls share.

use core::{
    fmt,
    mem::ManuallyDrop,
    num::NonZeroUsize,
    ops::Range,
    ptr::{self, NonNull},
};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, IntoRawFd, OwnedFd},
    vec::Vec,
};

use crate::{
    HostDescriptor, HostForkGuard, Kernel, Leaked, Linux,
    descriptor::{Mark, StaysNonblocking},
    kernel::released,
};
use worldports::{Fd, ForkGuard, IntoOwnedFd, IntoOwnedFdError, Leak, LendFd, Mapped, Mapping};

/// A run [`LibcOs`](super::LibcOs) mapped: one `munmap` of the run, through its kernel, when
/// dropped.
///
/// A drop whose `munmap` is refused (a run sealed by `Os::mseal` answers `EPERM`) leaves the run
/// mapped and tells the kernel ([`Leaked::Unmappable`]), as the other drops that cannot release
/// their resource do.
///
/// It remembers the process that made it. Dropped in any other (a forked child), it unmaps the
/// child's copy of the run and tells no kernel: see [`Kernel`], *Drops in another process*.
pub struct LibcMapping<K: Kernel = Linux> {
    ptr: NonNull<u8>,
    len: NonZeroUsize,
    guard: HostForkGuard,
    kernel: K,
}
// SAFETY: the run is raw memory this value owns; moving it to another thread moves the right
// to unmap it, and no thread-local state is involved. `K` is `Send`.
unsafe impl<K: Kernel> Send for LibcMapping<K> {}
// SAFETY: a shared reference gives out only the address and length, and `&K`, which is `Sync`.
unsafe impl<K: Kernel> Sync for LibcMapping<K> {}
impl<K: Kernel> fmt::Debug for LibcMapping<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibcMapping({:p}+{:#x})", self.ptr, self.len)
    }
}
impl<K: Kernel> LibcMapping<K> {
    /// The run at `ptr` of `len` bytes, owned from here on and unmapped through `kernel`.
    ///
    /// # Safety
    ///
    /// `[ptr, ptr + len)` is a mapped run nothing else owns: the value unmaps it when dropped.
    pub(crate) unsafe fn from_raw(ptr: NonNull<u8>, len: NonZeroUsize, kernel: K) -> Self {
        Self {
            ptr,
            len,
            guard: HostForkGuard::new(),
            kernel,
        }
    }
    /// Gives up the run without unmapping it, with the kernel it was made over.
    pub(crate) fn into_raw(self) -> (NonNull<u8>, NonZeroUsize, K) {
        let me = ManuallyDrop::new(self);
        // SAFETY: `me` is never dropped, so its kernel is read out once and owned by the caller.
        let kernel = unsafe { ptr::read(&raw const me.kernel) };
        (me.ptr, me.len, kernel)
    }
}
impl<K: Kernel> Leak for LibcMapping<K> {
    /// Tells the kernel the run is kept ([`Kernel::leak`]), then forgets it, mapped.
    #[track_caller]
    fn leak(self) {
        self.kernel.leak(Leaked::Mapping { addr: self.ptr, len: self.len });
        let _ = self.into_raw();
    }
}
// SAFETY: the run is this value's alone: it is unmapped only when the value is dropped or
// given to `munmap`, the calls that protect it or replace its pages take the value by
// reference (so a holder that keeps it has made none since), and there is no other handle.
unsafe impl<K: Kernel> Mapped for LibcMapping<K> {}
impl<K: Kernel> Mapping for LibcMapping<K> {
    #[track_caller]
    unsafe fn zero(&self, range: Range<usize>) {
        assert!(range.start <= range.end && range.end <= self.len.get(), "zero({range:?}) is outside the run of {} bytes", self.len);
        // SAFETY: `range` is inside the run (asserted above), which this mapping keeps mapped while
        // it lives (`Kernel`'s *Mapped* and *No effect on `Err`*); the caller guarantees it is writable and that nothing else accesses it now
        // (the trait's `# Safety`).
        unsafe { ptr::write_bytes(self.ptr.as_ptr().wrapping_add(range.start), 0, range.end - range.start) };
    }
    #[inline]
    fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }
    #[inline]
    fn len(&self) -> usize {
        self.len.get()
    }
}
impl<K: Kernel> Drop for LibcMapping<K> {
    fn drop(&mut self) {
        let (ptr, len, kernel) = (self.ptr, self.len, &self.kernel);
        if self.guard.is_forked() {
            // SAFETY: the run this value owns, as below, in this process's copy of the address
            // space: unmapped once here, straight through the system.
            let _ = unsafe { Linux.munmap(ptr, len) };
            return;
        }
        released(kernel, "LibcMapping::drop", false, &|f| write!(f, "{ptr:p}+{len:#x}"), || {
            // SAFETY: the run this value owns (`Kernel`'s *Mapped*, or a part a `munmap` left, *In
            // range*), unmapped once here. An `Err` unmapped nothing (*No effect on `Err`*), so
            // the run stays mapped, and nothing reads it after this value.
            let answer = unsafe { kernel.munmap(ptr, len) };
            if let Err(error) = &answer {
                kernel.leak(Leaked::Unmappable { addr: ptr, len, error });
            }
            answer
        });
    }
}

/// A descriptor, closed through its kernel when dropped in the process that made it, and
/// straight through the system, telling no kernel, in any other.
struct Closing<K: Kernel> {
    fd: ManuallyDrop<OwnedFd>,
    guard: HostForkGuard,
    kernel: K,
}
impl<K: Kernel> Closing<K> {
    fn new(fd: OwnedFd, kernel: K) -> Self {
        Self {
            fd: ManuallyDrop::new(fd),
            guard: HostForkGuard::new(),
            kernel,
        }
    }
    /// Gives up the descriptor without closing it, with its kernel.
    fn into_parts(self) -> (OwnedFd, K) {
        let mut me = ManuallyDrop::new(self);
        // SAFETY: `me` is never dropped, so the descriptor is taken out once.
        let fd = unsafe { ManuallyDrop::take(&mut me.fd) };
        // SAFETY: as for the descriptor: the kernel is read out once.
        let kernel = unsafe { ptr::read(&raw const me.kernel) };
        (fd, kernel)
    }
}
impl<K: Kernel> Drop for Closing<K> {
    fn drop(&mut self) {
        // SAFETY: `drop` runs once, and the descriptor is not used after it.
        let fd = unsafe { ManuallyDrop::take(&mut self.fd) };
        if self.guard.is_forked() {
            // The child's copy of the descriptor: closed by `OwnedFd`'s own drop.
            drop(fd);
            return;
        }
        let number = fd.as_raw_fd();
        // Closes this descriptor only (`Kernel`'s *Own descriptors*). Its answer is seen by the
        // kernel, and `drop` has no caller to report it to.
        released(&self.kernel, "LibcFd::drop", false, &|f| write!(f, "{number}"), || self.kernel.close(fd));
    }
}
impl<K: Kernel> fmt::Debug for Closing<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.fd.as_raw_fd())
    }
}

/// A descriptor [`LibcOs`](super::LibcOs) made: closed through its kernel when dropped.
///
/// The handle keeps a mark of what the world knows of its description: an eventfd and a
/// listener stay non-blocking, any other may be made blocking. A descriptor the world made is
/// marked when made, an adopted one (`Os::adopt_fd`) when adopted, and any other the first time
/// a call asks (one `getsockopt`, and for a non-socket one read of `/proc/self/fdinfo`). A call
/// through a marked handle asks the kernel nothing more: an eventfd write is one `write`.
pub struct LibcFd<K: Kernel = Linux>(Closing<K>, Mark);

impl<K: Kernel> LibcFd<K> {
    /// The descriptor, owned, closed through `kernel`.
    pub(crate) fn new(fd: OwnedFd, kernel: K) -> Self {
        Self(Closing::new(fd, kernel), Mark::new(StaysNonblocking::Unchecked))
    }
    /// The descriptor, owned, closed through `kernel`, and kept non-blocking as `stays` says.
    pub(crate) fn keeping(fd: OwnedFd, kernel: K, stays: StaysNonblocking) -> Self {
        Self(Closing::new(fd, kernel), Mark::new(stays))
    }
    /// Gives up the descriptor without closing it, with its kernel.
    pub(crate) fn into_parts(self) -> (OwnedFd, K) {
        self.0.into_parts()
    }
    /// The kernel it is closed through.
    pub(crate) const fn kernel(&self) -> &K {
        &self.0.kernel
    }
    /// The descriptor `Host`'s parts read, with the handle's mark, which a check of an unmarked
    /// descriptor fills in.
    #[inline]
    pub(crate) fn host_descriptor(&self) -> HostDescriptor<'_> {
        HostDescriptor::marked(self.as_fd(), &self.1)
    }
    /// Tells the kernel the socket is kept ([`Kernel::leak`]), then forgets it, open.
    #[track_caller]
    pub(crate) fn leak_socket(self) {
        self.0.kernel.leak(Leaked::Socket(self.as_fd()));
        let _ = self.into_parts().0.into_raw_fd();
    }
}
impl<K: Kernel> fmt::Debug for LibcFd<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibcFd({:?})", self.0)
    }
}
impl<K: Kernel> Leak for LibcFd<K> {
    /// Tells the kernel the descriptor is kept ([`Kernel::leak`]), then forgets it, open.
    #[track_caller]
    fn leak(self) {
        self.0.kernel.leak(Leaked::Fd(self.as_fd()));
        let (fd, _) = self.into_parts();
        let _ = fd.into_raw_fd();
    }
}
impl<K: Kernel> Fd for LibcFd<K> {}
impl<K: Kernel> AsFd for LibcFd<K> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.fd.as_fd()
    }
}
/// Gives the descriptor up without telling the kernel: [`IntoOwnedFd`] asks it first.
impl From<LibcFd> for OwnedFd {
    fn from(f: LibcFd) -> Self {
        f.into_parts().0
    }
}
impl<K: Kernel> LendFd for LibcFd<K> {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        Ok(self.as_fd())
    }
}
impl<K: Kernel> IntoOwnedFd for LibcFd<K> {
    /// Gives up the descriptor once its kernel lets it go ([`Kernel::hand_over`]).
    #[track_caller]
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>> {
        match self.0.kernel.hand_over(self.as_fd()) {
            Ok(()) => Ok(self.into_parts().0),
            Err(_) => Err(IntoOwnedFdError::new(self)),
        }
    }
}

/// A process descriptor [`LibcOs`](super::LibcOs) opened (`pidfd_open(2)`): the one descriptor
/// of `LibcOs` that signals take, and closed through its kernel when dropped.
pub struct LibcPidfd<K: Kernel = Linux>(LibcFd<K>);
impl<K: Kernel> LibcPidfd<K> {
    /// The pidfd `fd`, owned, closed through `kernel`.
    pub(crate) fn new(fd: OwnedFd, kernel: K) -> Self {
        Self(LibcFd::new(fd, kernel))
    }
}
impl<K: Kernel> fmt::Debug for LibcPidfd<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibcPidfd({:?})", self.0.0)
    }
}
impl<K: Kernel> Leak for LibcPidfd<K> {
    /// Tells the kernel the descriptor is kept ([`Kernel::leak`]), then forgets it, open.
    #[track_caller]
    fn leak(self) {
        self.0.leak();
    }
}
impl<K: Kernel> AsFd for LibcPidfd<K> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl<K: Kernel> LendFd for LibcPidfd<K> {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        Ok(self.as_fd())
    }
}
impl<K: Kernel> IntoOwnedFd for LibcPidfd<K> {
    /// Gives up the descriptor once its kernel lets it go ([`Kernel::hand_over`]).
    #[track_caller]
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>> {
        match self.0.0.kernel.hand_over(self.as_fd()) {
            Ok(()) => Ok(self.0.into_parts().0),
            Err(_) => Err(IntoOwnedFdError::new(self)),
        }
    }
}

/// The most ranges one `process_madvise(2)` takes (`IOV_MAX`).
pub(crate) const IOV_MAX: usize = 1024;

/// `range` of a run of `len` bytes, checked: `EINVAL` when it is empty or outside the run.
///
/// # Errors
/// `EINVAL` as above.
pub(crate) fn inside(range: &Range<usize>, len: usize) -> io::Result<()> {
    if range.start >= range.end || range.end > len {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    Ok(())
}

/// Returns the parts of the run `[base, base + len)` still provably the caller's after a
/// `MAP_FIXED` over `range` (offsets in the run) failed: the head before `range` and the tail
/// after it, as addresses.
///
/// A failed `MAP_FIXED` touches only `range`, and may have unmapped it; once unmapped, another
/// thread's `mmap` may take those addresses at any moment, so no reading of `/proc/self/maps`
/// can prove them ours. They are given up, never unmapped: whatever the kernel left there (the
/// old pages, or nothing) stays, a bounded leak on a failure path rather than an unmap of
/// memory another owner may hold.
pub(crate) fn fixed_survivors(base: usize, len: usize, range: &Range<usize>) -> Vec<Range<usize>> {
    [base..base + range.start, base + range.end..base + len].into_iter().filter(|r| r.start < r.end).collect()
}

/// The runs of `parts` (addresses inside the run at `base`), each a mapping of its own.
///
/// # Safety
///
/// The run at `base` was given up by its owner, and each of `parts` lies inside it, is still
/// mapped, and is owned by nothing else: each returned mapping unmaps its part when dropped.
pub(crate) unsafe fn runs<K: Kernel>(base: NonNull<u8>, parts: Vec<Range<usize>>, kernel: &K) -> Vec<LibcMapping<K>> {
    parts
        .into_iter()
        .filter_map(|r| {
            let p = NonNull::new(base.as_ptr().wrapping_add(r.start - base.as_ptr().addr()))?;
            let len = NonZeroUsize::new(r.end - r.start)?;
            // SAFETY: a part of the run the caller gave up, still mapped (this fn's `# Safety`).
            Some(unsafe { LibcMapping::from_raw(p, len, kernel.clone()) })
        })
        .collect()
}
