//! The values of the typed `ioctl` doors: a page scan of the caller's own mappings
//! (`PAGEMAP_SCAN`), and the device control calls of IOMMUFD and a DFL FPGA port.

use core::ops::{Range, RangeInclusive};
use std::vec::Vec;

use crate::world::flags::flag_set;

flag_set! {
    /// What `PAGEMAP_SCAN` reports of a page (`PAGE_IS_*` in `linux/fs.h`).
    #[derive(Default)]
    PageCategories(u64) {
        /// Write-protect tracking is on for the page (`PAGE_IS_WPALLOWED`).
        WP_ALLOWED = 1 << 0;
        /// The page was written since write-protect tracking began (`PAGE_IS_WRITTEN`).
        WRITTEN = 1 << 1;
        /// The page is backed by a file (`PAGE_IS_FILE`).
        FILE = 1 << 2;
        /// The page is in memory (`PAGE_IS_PRESENT`).
        PRESENT = 1 << 3;
        /// The page is in swap (`PAGE_IS_SWAPPED`).
        SWAPPED = 1 << 4;
        /// The page is the shared zero page (`PAGE_IS_PFNZERO`).
        PFN_ZERO = 1 << 5;
        /// The page is part of a huge page, hugetlb or transparent (`PAGE_IS_HUGE`).
        HUGE = 1 << 6;
        /// The page is soft-dirty (`PAGE_IS_SOFT_DIRTY`).
        SOFT_DIRTY = 1 << 7;
        /// The page is in a guard region (`PAGE_IS_GUARD`).
        GUARD = 1 << 8;
    }
}

impl PageCategories {
    /// Every category the kernel reports.
    pub const ALL: Self = Self::from_bits_retain((1 << 9) - 1);
}

/// What a `PAGEMAP_SCAN` looks for and reports, read-only: it never write-protects a page.
///
/// A page is reported when every category of `all_of` is set, none of `none_of` is, and (when
/// `any_of` is not empty) one of `any_of` is; the kernel reads `any_of` after inverting `none_of`,
/// so the two are kept apart.
///
/// ```
/// use worldports::{PageCategories, PageScan};
///
/// // A residency scan: the pages in memory or in swap, by the region.
/// let scan = PageScan::new()
///     .any_of(PageCategories::PRESENT.union(PageCategories::SWAPPED))
///     .returned(PageCategories::PRESENT.union(PageCategories::SWAPPED).union(PageCategories::HUGE))
///     .max_regions(512);
/// assert_ne!(scan, PageScan::new());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageScan {
    all_of: PageCategories,
    none_of: PageCategories,
    any_of: PageCategories,
    returned: PageCategories,
    max_regions: usize,
    max_pages: u64,
}

impl PageScan {
    /// Returns a scan of every page, reporting every category, in up to 512 regions.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            all_of: PageCategories::empty(),
            none_of: PageCategories::empty(),
            any_of: PageCategories::empty(),
            returned: PageCategories::ALL,
            max_regions: 512,
            max_pages: 0,
        }
    }
    /// Returns this scan reporting only pages with every category of `c`.
    #[must_use]
    pub const fn all_of(mut self, c: PageCategories) -> Self {
        self.all_of = c;
        self
    }
    /// Returns this scan reporting only pages with no category of `c`.
    #[must_use]
    pub const fn none_of(mut self, c: PageCategories) -> Self {
        self.none_of = c;
        self
    }
    /// Returns this scan reporting only pages with at least one category of `c`.
    #[must_use]
    pub const fn any_of(mut self, c: PageCategories) -> Self {
        self.any_of = c;
        self
    }
    /// Returns this scan reporting the categories `c` of each region (and merging regions whose
    /// reported categories agree).
    #[must_use]
    pub const fn returned(mut self, c: PageCategories) -> Self {
        self.returned = c;
        self
    }
    /// Returns this scan stopping after `n` regions (`vec_len`).
    #[must_use]
    pub const fn max_regions(mut self, n: usize) -> Self {
        self.max_regions = n;
        self
    }
    /// Returns this scan stopping after `n` reported pages (`max_pages`; 0 is no limit).
    #[must_use]
    pub const fn max_pages(mut self, n: u64) -> Self {
        self.max_pages = n;
        self
    }
    /// Returns the most regions one call reports.
    #[must_use]
    pub const fn region_limit(&self) -> usize {
        self.max_regions
    }
    /// Returns the kernel's masks: `(category_inverted, category_mask, category_anyof_mask,
    /// return_mask)`.
    #[must_use]
    pub const fn masks(&self) -> (u64, u64, u64, u64) {
        (self.none_of.bits(), self.all_of.bits() | self.none_of.bits(), self.any_of.bits(), self.returned.bits())
    }
    /// Returns the page limit, as the kernel takes it (0 is no limit).
    #[must_use]
    pub const fn page_limit(&self) -> u64 {
        self.max_pages
    }
    /// Returns whether this scan reports the categories `c`.
    #[must_use]
    pub const fn reports(&self, c: PageCategories) -> bool {
        self.returned.contains(c)
    }
}

impl Default for PageScan {
    fn default() -> Self {
        Self::new()
    }
}

/// One run of pages a `PAGEMAP_SCAN` reports, all with the same reported categories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageRegion {
    /// The run, as offsets in the mapping.
    pub range: Range<usize>,
    /// The run's categories, those the scan reports.
    pub categories: PageCategories,
}

/// A `PAGEMAP_SCAN`'s answer: the regions found, and where the walk stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageScanReport {
    /// The regions, ascending.
    pub regions: Vec<PageRegion>,
    /// The offset in the mapping where the walk stopped: the range's end when it walked it all,
    /// earlier when the regions or pages ran out, where the next scan resumes.
    pub walk_end: usize,
}

/// An IOMMUFD option (`IOMMU_OPTION`'s `option_id`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IommuOption {
    /// How the context charges pinned pages against `RLIMIT_MEMLOCK`: 0 per user, 1 per process
    /// (`IOMMU_OPTION_RLIMIT_MODE`, object 0).
    #[default]
    RlimitMode,
    /// Whether an IOAS maps with huge pages (`IOMMU_OPTION_HUGE_PAGES`, the IOAS as object).
    HugePages,
}

impl IommuOption {
    /// Returns the kernel's `option_id`.
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            Self::RlimitMode => 0,
            Self::HugePages => 1,
        }
    }
}

flag_set! {
    /// How `Os::iommufd_map` maps (`IOMMU_IOAS_MAP`'s `flags`).
    #[derive(Default)]
    IoasMapFlags(u32) {
        /// The map lands at the given IOVA, or fails (`IOMMU_IOAS_MAP_FIXED_IOVA`).
        FIXED_IOVA = 1 << 0;
        /// The device may write (`IOMMU_IOAS_MAP_WRITEABLE`).
        WRITEABLE = 1 << 1;
        /// The device may read (`IOMMU_IOAS_MAP_READABLE`).
        READABLE = 1 << 2;
    }
}

flag_set! {
    /// How `Os::vfio_map_dma` maps (`VFIO_IOMMU_MAP_DMA`'s `flags`).
    #[derive(Default)]
    VfioDmaFlags(u32) {
        /// The device may read (`VFIO_DMA_MAP_FLAG_READ`).
        READ = 1 << 0;
        /// The device may write (`VFIO_DMA_MAP_FLAG_WRITE`).
        WRITE = 1 << 1;
    }
}

/// The IOVA ranges an IOAS can map, and the alignment a map needs (`IOMMU_IOAS_IOVA_RANGES`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IovaRanges {
    /// The ranges, each `start..=last`.
    pub ranges: Vec<RangeInclusive<u64>>,
    /// The alignment of a map's IOVA and length (`out_iova_alignment`).
    pub alignment: u64,
}

#[cfg(test)]
mod tests {
    use super::{PageCategories as C, PageScan};

    /// The kernel inverts `category_inverted` before it tests `category_mask` and
    /// `category_anyof_mask`, so `none_of` is in both the inverted and the all-of mask, and
    /// `any_of` stands alone.
    #[test]
    fn a_scans_masks_are_the_kernels() {
        let scan = PageScan::new().all_of(C::PRESENT).none_of(C::SWAPPED).any_of(C::HUGE.union(C::FILE)).returned(C::PRESENT).max_pages(9);
        assert_eq!(
            scan.masks(),
            (C::SWAPPED.bits(), (C::PRESENT.union(C::SWAPPED)).bits(), (C::HUGE.union(C::FILE)).bits(), C::PRESENT.bits())
        );
        assert_eq!((scan.page_limit(), scan.region_limit()), (9, 512));
        assert_eq!(PageScan::default().masks(), (0, 0, 0, C::ALL.bits()));
        assert_eq!(C::ALL.bits(), 0x1ff);
    }
}
