//! `DmaBuf` and `OpaqueFd`: descriptors a device library imports, each with a kind label the
//! world carries and never reads.

use core::{any::type_name, fmt, marker::PhantomData};
use std::{
    io,
    os::fd::{BorrowedFd, OwnedFd},
};

use super::super::{AsDescriptor, Descriptors, IntoOwnedFd, IntoOwnedFdError, Leak, LendFd};

/// The kind label of a [`DmaBuf`] or an [`OpaqueFd`] nobody has labelled: the default.
///
/// A label names what the memory behind the descriptor is (a GPU's video memory, host pages of a
/// memfd) for a layer above the world that combines devices. The world never reads it and never
/// bounds it: it only carries it, so a layer's promise about the memory travels with the
/// descriptor through every world call that takes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Unlabelled;

/// A dma-buf: a descriptor the kernel's buffer-sharing framework made over memory, for devices
/// to import, its size in bytes, and a kind label `K`.
///
/// `F` is the world's descriptor type (`DmaBuf<FdOf<W>>`), so the dma-buf is a resource of the
/// world: its calls name it, and it closes when dropped. A crate over a device library takes a
/// `DmaBuf` where its import call takes a dma-buf (an RDMA registration of one, a GPU's import of
/// external memory), lends its number to a call that only reads it ([`LendFd`]) or gives it away
/// to one that keeps it ([`IntoOwnedFd`]), so the type says what the descriptor is wherever it
/// travels.
///
/// `K` is a label the world carries and never reads ([`Unlabelled`] unless a layer above names
/// one): a layer that knows what the memory is labels it once, with [`label`](Self::label),
/// and every call that takes the dma-buf keeps the label.
///
/// [`Os::udmabuf_create`](super::Os::udmabuf_create) makes one over a memfd's pages. One a device
/// library exported (a GPU's memory as a dma-buf) is adopted into the world first
/// ([`Os::adopt_fd`](super::Os::adopt_fd)) and then named one with [`DmaBuf::from_exported`].
///
/// Making one is safe for the memory: no device reaches the pages until a library imports the
/// dma-buf, and the promise about what the device then reads and writes is made at that import
/// call, which is the library's `unsafe` one. The same holds when the pages are also a UMEM's
/// ([`Net::xdp_umem_over`](crate::Net::xdp_umem_over)): each device's registration states its
/// own promise, and none of them lets a Rust reference reach the pages.
///
/// ```
/// use std::io;
///
/// use worldports::{DmaBuf, FdOf, LendFd, ShareFds};
///
/// /// What an RDMA registration of a dma-buf reads: the number and the length.
/// fn registration<W: ShareFds, K>(buf: &DmaBuf<FdOf<W>, K>) -> io::Result<(i32, usize)> {
///     use std::os::fd::AsRawFd;
///     Ok((buf.lend_fd()?.as_raw_fd(), buf.size()))
/// }
/// ```
///
/// A label is a promise, so naming one takes `unsafe`:
///
/// ```compile_fail,E0133
/// use worldports::DmaBuf;
///
/// struct VideoMemory;
/// fn label(buf: DmaBuf<std::fs::File>) -> DmaBuf<std::fs::File, VideoMemory> {
///     buf.label()
/// }
/// ```
pub struct DmaBuf<F, K = Unlabelled> {
    fd: F,
    size: usize,
    kind: PhantomData<fn() -> K>,
}

impl<F> DmaBuf<F> {
    /// Names `fd`, `size` bytes long, a dma-buf: one a device library exported and the world
    /// adopted. It is [`Unlabelled`].
    ///
    /// Nothing is checked here: a world checks the descriptor is a dma-buf before each call that
    /// sends the framework's requests on it, and refuses one that is not (`InvalidInput`), and
    /// an import call refuses a descriptor that is not a dma-buf (`EINVAL` or `EBADF`) and a
    /// `size` past the buffer's end.
    #[must_use]
    pub const fn from_exported(fd: F, size: usize) -> Self {
        Self { fd, size, kind: PhantomData }
    }
}

impl<F, K> DmaBuf<F, K> {
    /// Returns the dma-buf's size in bytes.
    #[must_use]
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Returns the world's descriptor of the dma-buf, to name it in a call of the world.
    #[must_use]
    pub const fn descriptor(&self) -> &F {
        &self.fd
    }

    /// Returns the world's descriptor, which no longer says it is a dma-buf.
    #[must_use]
    pub fn into_descriptor(self) -> F {
        self.fd
    }

    /// Returns the same dma-buf labelled `L`, in place of any label it had.
    ///
    /// # Safety
    ///
    /// The memory behind the dma-buf is what `L` says it is, as the crate that defines `L`
    /// documents the label's meaning. The world never reads a label, so a wrong one breaks no
    /// promise of the world's; it breaks the promise of the layer that relies on `L`, which is
    /// why naming one is the caller's word, given here.
    #[must_use]
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    pub unsafe fn label<L>(self) -> DmaBuf<F, L> {
        DmaBuf {
            fd: self.fd,
            size: self.size,
            kind: PhantomData,
        }
    }

    /// Returns the same dma-buf with its label dropped: saying less is always true.
    #[must_use]
    pub fn forget_label(self) -> DmaBuf<F> {
        DmaBuf {
            fd: self.fd,
            size: self.size,
            kind: PhantomData,
        }
    }
}

impl<F: fmt::Debug, K> fmt::Debug for DmaBuf<F, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DmaBuf").field("fd", &self.fd).field("size", &self.size).field("kind", &type_name::<K>()).finish()
    }
}

impl<P: Descriptors + ?Sized, F: AsDescriptor<P>, K> AsDescriptor<P> for DmaBuf<F, K> {
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        self.fd.as_descriptor()
    }
}

impl<F: LendFd, K> LendFd for DmaBuf<F, K> {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        self.fd.lend_fd()
    }
}

impl<F: IntoOwnedFd, K> IntoOwnedFd for DmaBuf<F, K> {
    /// Gives the descriptor away as the world's descriptor does; a refusal hands the `DmaBuf`
    /// back whole, label and all.
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>> {
        let size = self.size;
        self.fd.into_owned_fd().map_err(|refused| {
            IntoOwnedFdError::new(Self {
                fd: refused.into_inner(),
                size,
                kind: PhantomData,
            })
        })
    }
}

impl<F: Leak, K> Leak for DmaBuf<F, K> {
    /// Keeps the descriptor open for the rest of the process, as the world's descriptor does.
    #[inline]
    fn leak(self) {
        self.fd.leak();
    }
}

/// A descriptor a device library exported whose meaning only that library knows (a GPU
/// allocation's opaque handle), with a kind label `K` the world carries and never reads.
///
/// The world makes no call on it beyond those on any descriptor: it is closed when dropped, lent
/// or given away to the library that imports it, and sent to another process with the descriptor
/// calls ([`Net::send_fds`](crate::Net::send_fds)). The type says what the number is, so
/// it is not mistaken for a dma-buf, which the world does make calls on.
///
/// ```
/// use worldports::{OpaqueFd, Unlabelled};
///
/// let opaque: OpaqueFd<std::fs::File> = OpaqueFd::new(std::fs::File::open("/dev/null").expect("open"));
/// let _: &std::fs::File = opaque.descriptor();
/// let _: OpaqueFd<std::fs::File, Unlabelled> = opaque;
/// ```
pub struct OpaqueFd<F, K = Unlabelled> {
    fd: F,
    kind: PhantomData<fn() -> K>,
}

impl<F> OpaqueFd<F> {
    /// Names `fd` a library's opaque descriptor, [`Unlabelled`]. The world reads nothing of it,
    /// so nothing is promised.
    #[must_use]
    pub const fn new(fd: F) -> Self {
        Self { fd, kind: PhantomData }
    }
}

impl<F, K> OpaqueFd<F, K> {
    /// Returns the world's descriptor, to name it in a call of the world.
    #[must_use]
    pub const fn descriptor(&self) -> &F {
        &self.fd
    }

    /// Returns the world's descriptor, which no longer says what it is.
    #[must_use]
    pub fn into_descriptor(self) -> F {
        self.fd
    }

    /// Returns the same descriptor labelled `L`.
    ///
    /// # Safety
    ///
    /// As [`DmaBuf::label`]: what is behind the descriptor is what `L` says it is.
    #[must_use]
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    pub unsafe fn label<L>(self) -> OpaqueFd<F, L> {
        OpaqueFd { fd: self.fd, kind: PhantomData }
    }

    /// Returns the same descriptor with its label dropped.
    #[must_use]
    pub fn forget_label(self) -> OpaqueFd<F> {
        OpaqueFd { fd: self.fd, kind: PhantomData }
    }
}

impl<F: fmt::Debug, K> fmt::Debug for OpaqueFd<F, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpaqueFd").field("fd", &self.fd).field("kind", &type_name::<K>()).finish()
    }
}

impl<P: Descriptors + ?Sized, F: AsDescriptor<P>, K> AsDescriptor<P> for OpaqueFd<F, K> {
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        self.fd.as_descriptor()
    }
}

impl<F: LendFd, K> LendFd for OpaqueFd<F, K> {
    #[inline]
    fn lend_fd(&self) -> io::Result<BorrowedFd<'_>> {
        self.fd.lend_fd()
    }
}

impl<F: IntoOwnedFd, K> IntoOwnedFd for OpaqueFd<F, K> {
    /// Gives the descriptor away as the world's descriptor does; a refusal hands it back whole.
    fn into_owned_fd(self) -> Result<OwnedFd, IntoOwnedFdError<Self>> {
        self.fd.into_owned_fd().map_err(|refused| IntoOwnedFdError::new(Self::wrap(refused.into_inner())))
    }
}

impl<F, K> OpaqueFd<F, K> {
    const fn wrap(fd: F) -> Self {
        Self { fd, kind: PhantomData }
    }
}

impl<F: Leak, K> Leak for OpaqueFd<F, K> {
    /// Keeps the descriptor open for the rest of the process.
    #[inline]
    fn leak(self) {
        self.fd.leak();
    }
}

#[cfg(test)]
mod tests {
    use std::{format, string::String};

    use super::{DmaBuf, OpaqueFd, Unlabelled};

    /// A label of a test's own.
    struct Video;

    #[test]
    #[expect(unsafe_code, reason = "naming a label is the caller's word")]
    fn a_label_rides_along_and_comes_off() {
        let buf: DmaBuf<u32> = DmaBuf::from_exported(7, 4096);
        // SAFETY: `Video` is this test's own label, with no meaning to break.
        let video: DmaBuf<u32, Video> = unsafe { buf.label() };
        assert_eq!((video.size(), *video.descriptor()), (4096, 7));
        let debug: String = format!("{video:?}");
        assert!(debug.contains("Video"), "{debug}");
        let plain: DmaBuf<u32, Unlabelled> = video.forget_label();
        assert_eq!(plain.into_descriptor(), 7);
    }

    #[test]
    #[expect(unsafe_code, reason = "naming a label is the caller's word")]
    fn an_opaque_descriptor_carries_its_label() {
        let fd: OpaqueFd<u32> = OpaqueFd::new(9);
        // SAFETY: as above.
        let video: OpaqueFd<u32, Video> = unsafe { fd.label() };
        assert_eq!(video.forget_label().into_descriptor(), 9);
    }

    #[test]
    fn the_label_costs_nothing() {
        assert_eq!(size_of::<DmaBuf<u32, Video>>(), size_of::<DmaBuf<u32>>());
        assert_eq!(size_of::<OpaqueFd<u32, Video>>(), size_of::<u32>());
    }
}
