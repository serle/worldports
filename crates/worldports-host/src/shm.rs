//! `Host`'s shared memory: POSIX `shm_open` regions, mapped shared, over a `Kernel`.

use core::{
    fmt,
    mem::ManuallyDrop,
    num::NonZeroUsize,
    ptr::{self, NonNull},
};
use std::{
    ffi::CString,
    format, io,
    os::fd::{AsFd, BorrowedFd, IntoRawFd, OwnedFd},
    string::String,
};

use crate::{HostForkGuard, Kernel, Leaked, Linux, TypedCall, kernel::released};
use worldports::{ForkGuard, Leak, MapFlags, MemfdFlags, PageSize, Prot, Shm, ShmRegion, shm_calls};

/// [`Host`](struct@crate::Host)'s shared memory, over kernel `K` ([`Linux`] by default).
///
/// `shm_open` + `ftruncate` + `mmap(MAP_SHARED)` for base pages; a huge-page region is a
/// `memfd_create(MFD_HUGETLB)`, which has no name another process can open (named huge regions come
/// from a hugetlbfs mount the host model discovers). Each call tells `K` it starts and how it
/// ended, as [`LibcOs`](crate::LibcOs)'s do, and makes its kernel calls through `K`.
///
/// Its value over [`Linux`] is the constant of the same name, `PosixShm`; over another kernel it
/// is [`PosixShm::with_kernel`].
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct PosixShm<K: Kernel = Linux> {
    kernel: K,
}

/// [`PosixShm`](struct@PosixShm) over [`Linux`], as a value: `parts! { shm: PosixShm }`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `shm: PosixShm`")]
pub const PosixShm: PosixShm = PosixShm { kernel: Linux };

const _: () = assert!(size_of::<PosixShm>() == 0, "`PosixShm` is zero-sized over Linux");

impl<K: Kernel> PosixShm<K> {
    /// Returns the shared memory over `kernel`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(kernel: K) -> Self {
        Self { kernel }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }

    /// Lends `kernel` as the shared memory over it, for as long as the kernel lives.
    #[inline]
    pub(crate) const fn lend(kernel: &K) -> &Self {
        // SAFETY: `PosixShm<K>` is `#[repr(transparent)]` over its one field, a `K`, so a valid,
        // aligned reference to a `K` is one to a `PosixShm<K>`, for the same lifetime.
        unsafe { &*ptr::from_ref(kernel).cast::<Self>() }
    }
}

impl<K: Kernel> fmt::Debug for PosixShm<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PosixShm")
    }
}

/// A region [`PosixShm`](struct@PosixShm) mapped: the mapping and its descriptor, both released through its
/// kernel when dropped.
///
/// It remembers the process that made it. Dropped in any other (a forked child), it unmaps and
/// closes the child's copy and tells no kernel: see [`Kernel`], *Drops in another process*.
pub struct PosixRegion<K: Kernel = Linux> {
    ptr: NonNull<u8>,
    len: NonZeroUsize,
    fd: ManuallyDrop<OwnedFd>,
    guard: HostForkGuard,
    kernel: K,
}
impl<K: Kernel> fmt::Debug for PosixRegion<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PosixRegion")
            .field("ptr", &self.ptr)
            .field("len", &self.len)
            .field("fd", &self.fd)
            .finish_non_exhaustive()
    }
}
impl<K: Kernel> Leak for PosixRegion<K> {
    /// Tells the kernel the region is kept ([`Kernel::leak`]), then forgets it, mapped and open.
    #[track_caller]
    fn leak(self) {
        self.kernel.leak(Leaked::Region {
            addr: self.ptr,
            len: self.len.get(),
            fd: self.fd.as_fd(),
        });
        let mut me = ManuallyDrop::new(self);
        // SAFETY: `me` is never dropped: its descriptor is taken out once, then forgotten open.
        let _ = unsafe { ManuallyDrop::take(&mut me.fd) }.into_raw_fd();
        // SAFETY: as for the descriptor: the kernel is read out once, and dropped.
        drop(unsafe { ptr::read(&raw const me.kernel) });
    }
}
impl<K: Kernel> AsFd for PosixRegion<K> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}
// SAFETY: the region is a shared mapping; the handle is a pointer and a length, and what the
// bytes mean (and who may write them) is the caller's protocol, as for any shared memory. `K`
// is `Send`.
unsafe impl<K: Kernel> Send for PosixRegion<K> {}
// SAFETY: as `Send`: `&PosixRegion` hands out only the pointer, the length and `&K`.
unsafe impl<K: Kernel> Sync for PosixRegion<K> {}
impl<K: Kernel> ShmRegion for PosixRegion<K> {
    #[inline]
    fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }
    #[inline]
    fn len(&self) -> usize {
        self.len.get()
    }
}
impl<K: Kernel> Drop for PosixRegion<K> {
    fn drop(&mut self) {
        // SAFETY: `drop` runs once, and the descriptor is not used after it.
        let fd = unsafe { ManuallyDrop::take(&mut self.fd) };
        let (ptr, len, kernel) = (self.ptr, self.len, &self.kernel);
        if self.guard.is_forked() {
            // SAFETY: the mapping this region owns, as below, in this process's copy of the
            // address space: unmapped once here, straight through the system.
            let _ = unsafe { Linux.munmap(ptr, len) };
            drop(fd);
            return;
        }
        released(kernel, "PosixRegion::drop", false, &|f| write!(f, "{ptr:p}+{len:#x}"), || {
            // SAFETY: `ptr`/`len` are the mapping `map_over` made (`Kernel`'s *Mapped*), which
            // this region owns, unmapped once here. Its `Err` can only name a bad range, which
            // `map_over` rules out, and `drop` has no caller to report to.
            let unmapped = unsafe { kernel.munmap(ptr, len) };
            kernel.close(fd).and(unmapped)
        });
    }
}

/// Maps `len` bytes of `fd` shared over `kernel`; the region owns `fd` from here on.
#[track_caller]
fn map_over<K: Kernel>(kernel: &K, fd: OwnedFd, len: usize) -> io::Result<PosixRegion<K>> {
    let closing = |e: io::Error, fd: OwnedFd| {
        let _ = kernel.close(fd);
        Err(e)
    };
    let Some(n) = NonZeroUsize::new(len) else {
        return closing(io::Error::from_raw_os_error(libc::EINVAL), fd);
    };
    // SAFETY: no `MAP_FIXED`: a new shared mapping of an open descriptor; the kernel picks the
    // address. On `Ok` the region is `len` bytes of `fd` that nothing else owns (`Kernel`'s
    // *Mapped*), `len` being the size `ftruncate` set or `fstat` read (*True facts*).
    match unsafe { kernel.mmap(None, n, Prot::READ | Prot::WRITE, MapFlags::SHARED, Some(fd.as_fd()), 0) } {
        Ok(ptr) => Ok(PosixRegion {
            ptr,
            len: n,
            fd: ManuallyDrop::new(fd),
            guard: HostForkGuard::new(),
            kernel: kernel.clone(),
        }),
        Err(e) => closing(e, fd),
    }
}

/// `name` as a POSIX shared-memory name: one leading `/`, NUL-terminated.
fn shm_name(name: &str) -> io::Result<CString> {
    let n = if name.starts_with('/') { String::from(name) } else { format!("/{name}") };
    CString::new(n).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// The memfd flags of a huge-page region of `pages`.
fn huge(pages: PageSize) -> io::Result<MemfdFlags> {
    let size = match pages {
        PageSize::Huge2M => libc::MFD_HUGE_2MB,
        PageSize::Huge1G => libc::MFD_HUGE_1GB,
        _ => return Err(io::Error::from_raw_os_error(libc::EINVAL)),
    };
    Ok(MemfdFlags::from_bits_retain(libc::MFD_CLOEXEC | libc::MFD_HUGETLB | size))
}

/// Makes typed call `$marker` of `$shm` between its kernel's `enter` and `leave`.
macro_rules! typed {
    ($shm:expr, $marker:ident, $name:expr, $body:expr) => {{
        let detail = |f: &mut fmt::Formatter<'_>| f.write_str($name);
        let info = TypedCall::system::<shm_calls::$marker>(&detail);
        $shm.kernel.enter(&info)?;
        let entered = $crate::kernel::Entered::new(&$shm.kernel, &info);
        let answer = $crate::kernel::answer_of(|| $body);
        entered.leave(answer.as_ref().map(drop));
        answer
    }};
}

impl<K: Kernel> PosixShm<K> {
    #[track_caller]
    fn create_body(&self, name: &str, len: usize, pages: PageSize) -> io::Result<PosixRegion<K>> {
        let c = shm_name(name)?;
        let named = matches!(pages, PageSize::Base);
        let fd = if named { self.kernel.shm_open(&c, true)? } else { self.kernel.memfd_create(&c, huge(pages)?)? };
        let sized = match u64::try_from(len) {
            Ok(size) => self.kernel.ftruncate(fd.as_fd(), size),
            Err(_) => Err(io::Error::from_raw_os_error(libc::EFBIG)),
        };
        let made = match sized {
            Ok(()) => map_over(&self.kernel, fd, len),
            Err(e) => {
                let _ = self.kernel.close(fd);
                Err(e)
            }
        };
        // A region that could not be made leaves no name behind: the next `create` of it would
        // answer `EEXIST` for a region nobody has.
        if made.is_err() && named {
            let _ = self.kernel.shm_unlink(&c);
        }
        made
    }

    #[track_caller]
    fn open_body(&self, name: &str) -> io::Result<PosixRegion<K>> {
        let c = shm_name(name)?;
        let fd = self.kernel.shm_open(&c, false)?;
        match self
            .kernel
            .fstat(fd.as_fd())
            .and_then(|m| usize::try_from(m.len).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW)))
        {
            Ok(len) => map_over(&self.kernel, fd, len),
            Err(e) => {
                let _ = self.kernel.close(fd);
                Err(e)
            }
        }
    }
}

impl<K: Kernel> Shm for PosixShm<K> {
    type Region = PosixRegion<K>;
    #[track_caller]
    fn create(&self, name: &str, len: usize, pages: PageSize) -> io::Result<PosixRegion<K>> {
        typed!(self, Create, name, self.create_body(name, len, pages))
    }
    #[track_caller]
    fn open(&self, name: &str) -> io::Result<PosixRegion<K>> {
        typed!(self, Open, name, self.open_body(name))
    }
    #[track_caller]
    fn unlink(&self, name: &str) -> io::Result<()> {
        typed!(self, Unlink, name, self.kernel.shm_unlink(&shm_name(name)?))
    }
}
