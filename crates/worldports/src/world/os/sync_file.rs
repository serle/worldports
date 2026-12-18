//! Fences as kernel objects: `SyncFile`, a dma-buf's CPU access bracket (`CpuAccess`), and what
//! the kernel reports of a dma-buf and a sync file.

use core::{fmt, num::NonZeroUsize};
use std::{
    io,
    os::fd::{BorrowedFd, OwnedFd},
    string::String,
};

use super::super::{AsDescriptor, Descriptors, IntoOwnedFd, IntoOwnedFdError, Leak, LendFd};
use super::{DmaBuf, Interest, Os, PollEntry, Readiness};
use crate::Timestamp;

/// Which accesses a dma-buf call is about: the kernel's `DMA_BUF_SYNC_READ`, `_WRITE` or both.
///
/// For a CPU access bracket ([`Os::dma_buf_sync_start`]) it is what the CPU will do. For a fence
/// exported from a dma-buf ([`Os::dma_buf_export_sync_file`]) it is the access about to start:
/// `Read` waits for the writers only, `Write` for every reader and writer. For a fence imported
/// into one it is what the fence's work does to the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyncAccess {
    /// Reading (`DMA_BUF_SYNC_READ`, 1).
    Read,
    /// Writing (`DMA_BUF_SYNC_WRITE`, 2).
    Write,
    /// Reading and writing (`DMA_BUF_SYNC_RW`, 3).
    ReadWrite,
}

impl SyncAccess {
    /// Returns the kernel's bits for it.
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            Self::Read => 1,
            Self::Write => 2,
            Self::ReadWrite => 3,
        }
    }
}

/// A sync file: a descriptor holding fences (points after which some device's work is done),
/// readable once every one of them has signalled.
///
/// The kernel's one portable fence: a GPU queue, a display and a dma-buf export one and import
/// one, and a sync file crosses to another process as any descriptor does. `F` is the world's
/// descriptor type, so it closes when dropped.
///
/// [`signalled`](Self::signalled) answers without waiting and [`wait_by`](Self::wait_by) waits
/// until a deadline; both are a world's `poll` of the descriptor, so they are told as `os.poll`
/// and `os.poll_by`, and a simulated world answers them from its own model.
pub struct SyncFile<F> {
    fd: F,
}

impl<F> SyncFile<F> {
    /// Names `fd` a sync file: one a device library exported and the world adopted.
    ///
    /// # Safety
    ///
    /// `fd` is a sync file (the kernel's `sync_file` descriptor): a world's sync-file calls send
    /// its requests (`SYNC_IOC_MERGE`, `SYNC_IOC_FILE_INFO`) on it, which another driver would
    /// read as its own.
    #[must_use]
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    pub const unsafe fn from_exported(fd: F) -> Self {
        Self { fd }
    }

    /// Returns the world's descriptor of the sync file, to name it in a call of the world.
    #[must_use]
    pub const fn descriptor(&self) -> &F {
        &self.fd
    }

    /// Returns the world's descriptor, which no longer says it is a sync file.
    #[must_use]
    pub fn into_descriptor(self) -> F {
        self.fd
    }

    /// Returns whether every fence has signalled, without waiting: a zero-timeout poll.
    ///
    /// # Errors
    /// As the world's [`Os::poll`].
    pub fn signalled<O: Os<Fd = F>>(&self, os: &O) -> io::Result<bool>
    where
        F: AsDescriptor<O> + Sync,
    {
        let mut entries = [PollEntry::new(&self.fd, Interest::READABLE)];
        Ok(os.poll(&mut entries)?.is_some() && entries[0].readiness.contains(Readiness::READABLE))
    }

    /// Waits until every fence has signalled, `Ok(Some(()))`, or the world's clock reaches
    /// `deadline`, `Ok(None)`.
    ///
    /// # Errors
    /// As the world's [`Os::poll_by`]: `EINTR` when a signal arrives first.
    pub fn wait_by<O: Os<Fd = F>>(&self, os: &O, deadline: Timestamp) -> io::Result<Option<()>>
    where
        F: AsDescriptor<O> + Sync,
    {
        let mut entries = [PollEntry::new(&self.fd, Interest::READABLE)];
        Ok(os
            .poll_by(&mut entries, deadline)?
            .map(NonZeroUsize::get)
            .filter(|_| entries[0].readiness.contains(Readiness::READABLE))
            .map(drop))
    }
}

impl<F: fmt::Debug> fmt::Debug for SyncFile<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SyncFile").field(&self.fd).finish()
    }
}

impl<P: Descriptors + ?Sized, F: AsDescriptor<P>> AsDescriptor<P> for SyncFile<F> {
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        self.fd.as_descriptor()
    }
}

impl<F: LendFd> LendFd for SyncFile<F> {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        self.fd.lend_fd()
    }
}

impl<F: IntoOwnedFd> IntoOwnedFd for SyncFile<F> {
    /// Gives the descriptor away as the world's descriptor does; a refusal hands it back whole.
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>> {
        self.fd.into_owned_fd().map_err(|refused| IntoOwnedFdError::new(Self { fd: refused.into_inner() }))
    }
}

impl<F: Leak> Leak for SyncFile<F> {
    /// Keeps the descriptor open for the rest of the process.
    #[inline]
    fn leak(self) {
        self.fd.leak();
    }
}

/// Where a sync file's fences stand: `SYNC_IOC_FILE_INFO`'s answer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SyncFileInfo {
    /// The name its maker gave it.
    pub name: String,
    /// `1` when every fence has signalled, `0` while any is pending, and a negated `errno` when
    /// one ended in error.
    pub status: i32,
    /// How many fences it holds.
    pub fences: u32,
}

impl SyncFileInfo {
    /// Returns the report of `fences` fences named `name` at `status`: for a world's own answer.
    #[must_use]
    pub const fn new(name: String, status: i32, fences: u32) -> Self {
        Self { name, status, fences }
    }
}

/// What the kernel reports of a dma-buf: its line in `/proc/self/fdinfo`.
///
/// The exporter is how a layer above checks a dma-buf it imports is the kind it was told (a
/// GPU's video memory is exported by its driver's module, a memfd's pages by `udmabuf`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DmaBufInfo {
    /// The size in bytes (`size`).
    pub size: u64,
    /// The name of the module that exported it (`exp_name`): `udmabuf`, `nv_dmabuf`, `drm`.
    pub exporter: String,
    /// The name its exporter or a user gave it (`name`), if any.
    pub name: Option<String>,
    /// The buffer's inode number (`ino`): the same for every descriptor of one buffer, in any
    /// process, so two descriptors name one buffer exactly when their inodes are equal.
    pub inode: u64,
    /// How many references the kernel holds to the buffer's file (`count`).
    pub count: u64,
}

impl DmaBufInfo {
    /// Returns a report: for a world's own answer.
    #[must_use]
    pub const fn new(size: u64, exporter: String, name: Option<String>, inode: u64, count: u64) -> Self {
        Self { size, exporter, name, inode, count }
    }
}

/// A bracket of CPU access to a dma-buf's mapping: started by [`CpuAccess::start`]
/// (`DMA_BUF_IOCTL_SYNC` with `DMA_BUF_SYNC_START`), ended by [`end`](Self::end) or the drop
/// (`DMA_BUF_SYNC_END`).
///
/// The exporter makes the CPU's view coherent at the start (waiting for device writes, and
/// cleaning or invalidating caches on hardware that needs it) and hands the bytes back to the
/// devices at the end. Read and write the mapping only inside the bracket.
///
/// ```no_run
/// use std::io;
///
/// use worldports::{CpuAccess, DmaBuf, Os, SyncAccess};
///
/// /// Reads a dma-buf's mapping between the bracket's start and end.
/// fn read_quotes<O: Os, K>(os: &O, buf: &DmaBuf<O::Fd, K>) -> io::Result<()> {
///     let access = CpuAccess::start(os, buf, SyncAccess::Read)?;
///     // ... read the mapping through raw pointers ...
///     access.end()
/// }
/// ```
#[must_use = "the bracket ends when dropped: read and write the mapping while it lives"]
pub struct CpuAccess<'a, O: Os, K> {
    os: &'a O,
    buf: &'a DmaBuf<O::Fd, K>,
    access: SyncAccess,
    ended: bool,
}

impl<'a, O: Os, K> CpuAccess<'a, O, K> {
    /// Starts CPU `access` to `buf`'s mapping.
    ///
    /// # Errors
    /// As [`Os::dma_buf_sync_start`].
    #[track_caller]
    pub fn start(os: &'a O, buf: &'a DmaBuf<O::Fd, K>, access: SyncAccess) -> io::Result<Self> {
        os.dma_buf_sync_start(buf, access)?;
        Ok(Self { os, buf, access, ended: false })
    }

    /// Returns the access the bracket was started for.
    #[must_use]
    pub const fn access(&self) -> SyncAccess {
        self.access
    }

    /// Ends the bracket, answering the end's error; the drop ends it too, ignoring one.
    ///
    /// # Errors
    /// As [`Os::dma_buf_sync_end`].
    #[track_caller]
    pub fn end(mut self) -> io::Result<()> {
        self.ended = true;
        self.os.dma_buf_sync_end(self.buf, self.access)
    }
}

impl<O: Os, K> Drop for CpuAccess<'_, O, K> {
    fn drop(&mut self) {
        if !self.ended {
            // An end has no failure the program could act on: the exporter refuses only a
            // request it does not know, which the start already asked.
            let _ = self.os.dma_buf_sync_end(self.buf, self.access);
        }
    }
}

impl<O: Os, K> fmt::Debug for CpuAccess<'_, O, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuAccess").field("access", &self.access).field("ended", &self.ended).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::SyncAccess;

    #[test]
    fn the_access_bits_are_the_kernels() {
        assert_eq!([SyncAccess::Read, SyncAccess::Write, SyncAccess::ReadWrite].map(SyncAccess::bits), [1, 2, 3]);
    }
}
