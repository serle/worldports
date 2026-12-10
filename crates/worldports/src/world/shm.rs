//! The shared-memory part: `Shm` and its regions.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::{fmt, io};

use super::{AsDescriptor, Descriptors, Leak, unsupported};

/// The page size a shared region asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageSize {
    /// The base page (4 KiB).
    Base,
    /// 2 MiB huge pages.
    Huge2M,
    /// 1 GiB huge pages.
    Huge1G,
}

/// A mapped shared-memory region, unmapped when dropped; its descriptor is how a peer reaches
/// it.
pub trait ShmRegion: fmt::Debug + Send + Sync + Sized + Leak {
    /// Returns a raw pointer to the mapping's first byte.
    fn as_ptr(&self) -> *mut u8;
    /// Returns the mapping's length in bytes.
    fn len(&self) -> usize;
    /// Checks whether the mapping is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Named shared-memory regions; a world owns the names.
///
/// Each call has a default answering `ErrorKind::Unsupported`, for a world with no shared memory.
pub trait Shm: Send + Sync + Sized + Clone + Descriptors {
    /// A mapped region.
    type Region: ShmRegion + AsDescriptor<Self>;
    /// Creates a region of `len` bytes and maps it shared.
    ///
    /// On base pages it is the POSIX region `name` (`shm_open(O_CREAT | O_EXCL)`), which another
    /// process opens by name and which is refused when it exists. On huge pages it is an
    /// anonymous `memfd_create(MFD_HUGETLB)` of that page size: `name` only labels it (in
    /// `/proc/<pid>/maps`), [`open`](Shm::open) cannot reach it, and it is shared by passing its
    /// descriptor (named huge regions come from a hugetlbfs mount).
    ///
    /// # Errors
    /// `EEXIST` when a base-page region `name` exists; otherwise as `shm_open` or
    /// `memfd_create`, `ftruncate` and `mmap` (`ENOMEM` when the huge page pool is short).
    fn create(&self, name: &str, len: usize, pages: PageSize) -> io::Result<Self::Region> {
        let _ = (name, len, pages);
        Err(unsupported())
    }
    /// Maps the existing region `name`, whole.
    ///
    /// # Errors
    /// As `shm_open`, `fstat` and `mmap`.
    fn open(&self, name: &str) -> io::Result<Self::Region> {
        let _ = (name,);
        Err(unsupported())
    }
    /// Removes the name; mappings stay valid until dropped.
    ///
    /// # Errors
    /// As `shm_unlink`.
    fn unlink(&self, name: &str) -> io::Result<()> {
        let _ = (name,);
        Err(unsupported())
    }
}
