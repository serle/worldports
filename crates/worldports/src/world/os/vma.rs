//! One area of the process's address space, as the kernel keeps it.

use core::ops::Range;

use crate::world::os::Prot;

/// One area of the process's address space (a line of `/proc/self/maps`), as `Os::procmap_query`
/// answers it.
///
/// The kernel joins neighbours that agree in everything, so one area may span several mappings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Vma {
    /// The area's addresses.
    pub range: Range<usize>,
    /// The access its pages allow.
    pub prot: Prot,
    /// Whether it is shared (`MAP_SHARED`).
    pub shared: bool,
    /// The size of the pages it is made of: a huge page's for one of a huge-page pool
    /// (hugetlbfs) or of a device file that maps in huge pages, else `Os::page_size`'s.
    /// Transparent huge pages do not show here: `Os::pagemap_scan_addresses` finds them.
    pub page_size: usize,
    /// Where it starts in its file; 0 without one.
    pub offset: u64,
    /// Its file's inode number; 0 without a file.
    pub inode: u64,
}
