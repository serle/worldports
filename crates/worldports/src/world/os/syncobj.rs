//! `Syncobj`: a DRM synchronisation object, a container of fences with a timeline of points.

use core::fmt;

use super::super::{AsDescriptor, Descriptors, Leak};

/// A DRM synchronisation object (`drm_syncobj`): a container a GPU queue signals and waits on,
/// holding one fence (a binary syncobj) or a timeline of points, each a `u64` that only grows.
///
/// It lives in a DRM device file of its own: the world opens a render node for each one, holds
/// the object by its handle in that file, and closing the file when the value is dropped frees
/// the handle. Owning the file keeps the handle's lifetime the value's, with no device object to
/// outlive. A syncobj crosses to a library or another process as a descriptor
/// ([`Os::syncobj_export`](super::Os::syncobj_export)), and a point crosses as a sync file
/// ([`Os::syncobj_export_sync_file`](super::Os::syncobj_export_sync_file)).
///
/// Point `0` is the binary form: signalling it replaces the object's fence, and waiting on it
/// waits for that fence. A timeline point `n > 0` is signalled once, and waiting on it waits for
/// every point up to `n`.
pub struct Syncobj<F> {
    file: F,
    handle: u32,
}

impl<F> Syncobj<F> {
    /// Names the syncobj `handle` of the DRM device file `file`: for a world's own constructor.
    ///
    /// # Safety
    ///
    /// `file` is a DRM device file (a render or primary node) that holds the syncobj `handle`,
    /// and nothing else uses the handle: a world's syncobj calls send the DRM requests on `file`
    /// naming `handle`, which another driver would read as its own requests.
    #[must_use]
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    pub const unsafe fn from_handle(file: F, handle: u32) -> Self {
        Self { file, handle }
    }

    /// Returns the DRM device file the object lives in.
    #[must_use]
    pub const fn file(&self) -> &F {
        &self.file
    }

    /// Returns the object's handle in its file.
    #[must_use]
    pub const fn handle(&self) -> u32 {
        self.handle
    }
}

impl<F: fmt::Debug> fmt::Debug for Syncobj<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Syncobj").field("file", &self.file).field("handle", &self.handle).finish()
    }
}

impl<P: Descriptors + ?Sized, F: AsDescriptor<P>> AsDescriptor<P> for Syncobj<F> {
    /// Returns its DRM device file's descriptor.
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        self.file.as_descriptor()
    }
}

impl<F: Leak> Leak for Syncobj<F> {
    /// Keeps the object, and its file, for the rest of the process.
    #[inline]
    fn leak(self) {
        self.file.leak();
    }
}
