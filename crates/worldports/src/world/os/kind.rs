//! What a descriptor is: the check an import makes before it trusts a number another process or a
//! library handed over.

use std::path::PathBuf;

use super::Seals;

/// What a descriptor is, as far as a sharing layer needs to know ([`Os::descriptor_kind`]).
///
/// A layer that imports a descriptor checks its kind before it treats it as one: an opaque
/// device export answers [`Other`](DescriptorKind::Other) with the path it is a file of, not
/// [`DmaBuf`](DescriptorKind::DmaBuf).
///
/// [`Os::descriptor_kind`]: crate::Os::descriptor_kind
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DescriptorKind {
    /// A dma-buf (its filesystem is the dma-buf filesystem); [`Os::dma_buf_info`] reads its
    /// exporter and size.
    ///
    /// [`Os::dma_buf_info`]: crate::Os::dma_buf_info
    DmaBuf,
    /// A sync file: a fence that signals once.
    SyncFile,
    /// A memfd, with its seals.
    Memfd {
        /// The seals it holds.
        seals: Seals,
    },
    /// A character or block device node.
    Device {
        /// The node's path.
        path: PathBuf,
        /// The device's major and minor numbers.
        rdev: (u32, u32),
        /// Whether it is a block device.
        block: bool,
    },
    /// Anything else, by the path the kernel names it with (`anon_inode:[eventfd]`,
    /// `socket:[…]`, a file's path).
    Other {
        /// The kernel's name for it.
        path: PathBuf,
    },
}
