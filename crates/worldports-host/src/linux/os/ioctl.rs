//! The typed `ioctl`s `Os` makes: `PAGEMAP_SCAN` on the caller's own page tables, and the device
//! control requests of IOMMUFD (`/dev/iommu`) and a DFL FPGA port (`/dev/dfl-port.N`). Each
//! request's structure is the kernel's (v7.0 uapi), its size checked at compile time.

use core::{mem::size_of, ops::Range};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    vec,
    vec::Vec,
};

use super::check;
use worldports::{IoasMapFlags, IommuOption, IovaRanges, PageCategories, PageRegion, PageScan, PageScanReport};

/// `PAGEMAP_SCAN`: `_IOWR('f', 16, struct pm_scan_arg)`.
const PAGEMAP_SCAN: libc::Ioctl = 0xC060_6610;
/// `IOMMU_IOAS_IOVA_RANGES`: `_IO(';', 0x84)`; IOMMUFD's structures carry their own size.
const IOMMU_IOAS_IOVA_RANGES: libc::Ioctl = 0x3B84;
/// `IOMMU_IOAS_MAP`: `_IO(';', 0x85)`.
const IOMMU_IOAS_MAP: libc::Ioctl = 0x3B85;
/// `IOMMU_IOAS_UNMAP`: `_IO(';', 0x86)`.
const IOMMU_IOAS_UNMAP: libc::Ioctl = 0x3B86;
/// `IOMMU_OPTION`: `_IO(';', 0x87)`.
const IOMMU_OPTION: libc::Ioctl = 0x3B87;
/// `IOMMU_OPTION_OP_SET`.
const OPTION_OP_SET: u16 = 0;
/// `IOMMU_OPTION_OP_GET`.
const OPTION_OP_GET: u16 = 1;
/// `DFL_FPGA_PORT_DMA_MAP`: `_IO(DFL_FPGA_MAGIC 0xB6, DFL_PORT_BASE 0x40 + 3)`.
const DFL_FPGA_PORT_DMA_MAP: libc::Ioctl = 0xB643;
/// `DFL_FPGA_PORT_DMA_UNMAP`: `_IO(0xB6, 0x40 + 4)`.
const DFL_FPGA_PORT_DMA_UNMAP: libc::Ioctl = 0xB644;
/// `UDMABUF_CREATE`: `_IOW('u', 0x42, struct udmabuf_create)`.
const UDMABUF_CREATE: libc::Ioctl = 0x4018_7542;
/// `UDMABUF_CREATE_LIST`: `_IOW('u', 0x43, struct udmabuf_create_list)`, an 8-byte header.
const UDMABUF_CREATE_LIST: libc::Ioctl = 0x4008_7543;
/// `UDMABUF_FLAGS_CLOEXEC`.
const UDMABUF_FLAGS_CLOEXEC: u32 = 0x01;

/// `struct pm_scan_arg`.
#[repr(C)]
struct PmScanArg {
    size: u64,
    flags: u64,
    start: u64,
    end: u64,
    walk_end: u64,
    vec: u64,
    vec_len: u64,
    max_pages: u64,
    category_inverted: u64,
    category_mask: u64,
    category_anyof_mask: u64,
    return_mask: u64,
}

/// `struct page_region`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PageRegionRaw {
    start: u64,
    end: u64,
    categories: u64,
}

/// `struct iommu_option`.
#[repr(C)]
struct IommuOptionArg {
    size: u32,
    option_id: u32,
    op: u16,
    reserved: u16,
    object_id: u32,
    val64: u64,
}

/// `struct iommu_ioas_map`.
#[repr(C)]
struct IoasMap {
    size: u32,
    flags: u32,
    ioas_id: u32,
    reserved: u32,
    user_va: u64,
    length: u64,
    iova: u64,
}

/// `struct iommu_ioas_unmap`.
#[repr(C)]
struct IoasUnmap {
    size: u32,
    ioas_id: u32,
    iova: u64,
    length: u64,
}

/// `struct iommu_ioas_iova_ranges`.
#[repr(C)]
struct IoasIovaRanges {
    size: u32,
    ioas_id: u32,
    num_iovas: u32,
    reserved: u32,
    allowed_iovas: u64,
    out_iova_alignment: u64,
}

/// `struct iommu_iova_range`: `start..=last`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IovaRange {
    start: u64,
    last: u64,
}

/// `struct dfl_fpga_port_dma_map`.
#[repr(C)]
struct DflDmaMap {
    argsz: u32,
    flags: u32,
    user_addr: u64,
    length: u64,
    iova: u64,
}

/// `struct dfl_fpga_port_dma_unmap`.
#[repr(C)]
struct DflDmaUnmap {
    argsz: u32,
    flags: u32,
    iova: u64,
}

const _: () = {
    assert!(size_of::<PmScanArg>() == 0x60);
    assert!(size_of::<PageRegionRaw>() == 24);
    assert!(size_of::<IommuOptionArg>() == 24);
    assert!(size_of::<IoasMap>() == 40);
    assert!(size_of::<IoasUnmap>() == 24);
    assert!(size_of::<IoasIovaRanges>() == 32);
    assert!(size_of::<IovaRange>() == 16);
    assert!(size_of::<DflDmaMap>() == 32);
    assert!(size_of::<DflDmaUnmap>() == 16);
};

/// A structure's size as its `size` or `argsz` field holds it; every structure here is under
/// 256 bytes (asserted above), so the conversion never fails.
pub(super) const fn size32<T>() -> u32 {
    let n = size_of::<T>();
    assert!(n < 256);
    #[expect(clippy::cast_possible_truncation, reason = "asserted under 256 on the line above")]
    let n32 = n as u32;
    n32
}

/// A `u64` the kernel answered, as an address or length of this process.
fn usize_of(v: u64) -> io::Result<usize> {
    usize::try_from(v).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))
}

/// `PAGEMAP_SCAN` over `range` of the run at `base`, read-only: the regions found and where the
/// walk stopped, as offsets in the run.
///
/// Sound for any range: with `flags` 0 the kernel write-protects nothing and changes no page; it
/// reads the page tables and writes only the regions buffer made here.
pub(crate) fn pagemap_scan(base: usize, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
    // Opened for each call: a descriptor kept across a `fork` would scan the parent's pages.
    let pagemap = File::open("/proc/self/pagemap")?;
    let mut regions = vec![PageRegionRaw::default(); scan.region_limit()];
    let (category_inverted, category_mask, category_anyof_mask, return_mask) = scan.masks();
    let mut arg = PmScanArg {
        size: size_of::<PmScanArg>() as u64,
        flags: 0,
        start: base.wrapping_add(range.start) as u64,
        end: base.wrapping_add(range.end) as u64,
        walk_end: 0,
        vec: regions.as_mut_ptr().addr() as u64,
        vec_len: regions.len() as u64,
        max_pages: scan.page_limit(),
        category_inverted,
        category_mask,
        category_anyof_mask,
        return_mask,
    };
    // SAFETY: `pagemap` is this process's `/proc/self/pagemap`, whose `PAGEMAP_SCAN` takes `struct
    // pm_scan_arg` (its size set); with flags 0 it changes no page and writes at most `vec_len`
    // regions to `vec`, which is `regions`, that long and writable.
    let n = check(unsafe { libc::ioctl(pagemap.as_raw_fd(), PAGEMAP_SCAN, &raw mut arg) })?;
    regions.truncate(usize::try_from(n).unwrap_or(0));
    let offset = |a: u64| usize_of(a).map(|a| a.wrapping_sub(base));
    let regions = regions
        .iter()
        .map(|r| {
            Ok(PageRegion {
                range: offset(r.start)?..offset(r.end)?,
                categories: PageCategories::from_bits_retain(r.categories),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    Ok(PageScanReport {
        regions,
        walk_end: offset(arg.walk_end)?,
    })
}

/// `IOMMU_OPTION`: reads `option` of `object_id` (`set` `None`), or sets it; the value after.
///
/// # Safety
///
/// `fd` is an IOMMUFD descriptor (`/dev/iommu`): another driver may read the request number as its
/// own and write past the argument.
pub(crate) unsafe fn iommufd_option(fd: BorrowedFd<'_>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
    let mut arg = IommuOptionArg {
        size: size32::<IommuOptionArg>(),
        option_id: option.bits(),
        op: if set.is_some() { OPTION_OP_SET } else { OPTION_OP_GET },
        reserved: 0,
        object_id,
        val64: set.unwrap_or(0),
    };
    // SAFETY: `fd` is an IOMMUFD descriptor (this fn's `# Safety`), whose `IOMMU_OPTION` reads and
    // writes `struct iommu_option`, `arg`, its size set.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), IOMMU_OPTION, &raw mut arg) })?;
    Ok(arg.val64)
}

/// `IOMMU_IOAS_IOVA_RANGES` of `ioas_id`: asked again with room for as many ranges as the
/// kernel's `EMSGSIZE` says it has, until they fit.
///
/// # Safety
///
/// As [`iommufd_option`]: `fd` is an IOMMUFD descriptor.
pub(crate) unsafe fn iommufd_iova_ranges(fd: BorrowedFd<'_>, ioas_id: u32) -> io::Result<IovaRanges> {
    let mut ranges: Vec<IovaRange> = Vec::new();
    loop {
        let mut arg = IoasIovaRanges {
            size: size32::<IoasIovaRanges>(),
            ioas_id,
            num_iovas: u32::try_from(ranges.len()).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?,
            reserved: 0,
            allowed_iovas: ranges.as_mut_ptr().addr() as u64,
            out_iova_alignment: 0,
        };
        // SAFETY: `fd` is an IOMMUFD descriptor (this fn's `# Safety`), whose
        // `IOMMU_IOAS_IOVA_RANGES` reads `arg` and writes at most `num_iovas` ranges to
        // `allowed_iovas`, which is `ranges`, that long and writable.
        match check(unsafe { libc::ioctl(fd.as_raw_fd(), IOMMU_IOAS_IOVA_RANGES, &raw mut arg) }) {
            Ok(_) => {
                ranges.truncate(usize_of(u64::from(arg.num_iovas))?);
                return Ok(IovaRanges {
                    ranges: ranges.iter().map(|r| r.start..=r.last).collect(),
                    alignment: arg.out_iova_alignment,
                });
            }
            Err(e) if e.raw_os_error() == Some(libc::EMSGSIZE) && usize_of(u64::from(arg.num_iovas))? > ranges.len() => {
                ranges.resize(usize_of(u64::from(arg.num_iovas))?, IovaRange::default());
            }
            Err(e) => return Err(e),
        }
    }
}

/// `IOMMU_IOAS_MAP` of `[user_va, user_va + length)` into `ioas_id`, at `iova` with
/// `FIXED_IOVA`; the IOVA it landed at.
///
/// # Safety
///
/// `fd` is an IOMMUFD descriptor, as [`iommufd_option`]; the range is memory the caller owns, and
/// while it stays mapped `WRITEABLE` the device may write it at any moment, so no Rust reference
/// points into it until it is unmapped.
pub(crate) unsafe fn iommufd_map(fd: BorrowedFd<'_>, ioas_id: u32, user_va: usize, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
    let mut arg = IoasMap {
        size: size32::<IoasMap>(),
        flags: flags.bits(),
        ioas_id,
        reserved: 0,
        user_va: user_va as u64,
        length,
        iova,
    };
    // SAFETY: `fd` is an IOMMUFD descriptor, whose `IOMMU_IOAS_MAP` reads and writes `arg`, its size
    // set; the device's later access to the range is the caller's (this fn's `# Safety`).
    check(unsafe { libc::ioctl(fd.as_raw_fd(), IOMMU_IOAS_MAP, &raw mut arg) })?;
    Ok(arg.iova)
}

/// `IOMMU_IOAS_UNMAP` of `[iova, iova + length)` from `ioas_id`; the bytes unmapped.
///
/// # Safety
///
/// As [`iommufd_option`]: `fd` is an IOMMUFD descriptor.
pub(crate) unsafe fn iommufd_unmap(fd: BorrowedFd<'_>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
    let mut arg = IoasUnmap {
        size: size32::<IoasUnmap>(),
        ioas_id,
        iova,
        length,
    };
    // SAFETY: `fd` is an IOMMUFD descriptor, whose `IOMMU_IOAS_UNMAP` reads and writes `arg`, its
    // size set.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), IOMMU_IOAS_UNMAP, &raw mut arg) })?;
    Ok(arg.length)
}

/// `DFL_FPGA_PORT_DMA_MAP` of `[user_addr, user_addr + length)`; the IOVA the port gave it.
///
/// # Safety
///
/// `fd` is a DFL FPGA port descriptor (`/dev/dfl-port.N`): another driver may read the request
/// number as its own. The range is memory the caller owns, and while it stays mapped the
/// accelerator may write it at any moment, so no Rust reference points into it until it is
/// unmapped.
pub(crate) unsafe fn dfl_port_dma_map(fd: BorrowedFd<'_>, user_addr: usize, length: u64) -> io::Result<u64> {
    let mut arg = DflDmaMap {
        argsz: size32::<DflDmaMap>(),
        flags: 0,
        user_addr: user_addr as u64,
        length,
        iova: 0,
    };
    // SAFETY: `fd` is a DFL port descriptor, whose `DFL_FPGA_PORT_DMA_MAP` reads and writes `arg`,
    // its `argsz` set; the accelerator's later access is the caller's (this fn's `# Safety`).
    check(unsafe { libc::ioctl(fd.as_raw_fd(), DFL_FPGA_PORT_DMA_MAP, &raw mut arg) })?;
    Ok(arg.iova)
}

/// `DFL_FPGA_PORT_DMA_UNMAP` of the map at `iova`.
///
/// # Safety
///
/// As [`dfl_port_dma_map`]: `fd` is a DFL FPGA port descriptor.
pub(crate) unsafe fn dfl_port_dma_unmap(fd: BorrowedFd<'_>, iova: u64) -> io::Result<()> {
    let mut arg = DflDmaUnmap {
        argsz: size32::<DflDmaUnmap>(),
        flags: 0,
        iova,
    };
    // SAFETY: `fd` is a DFL port descriptor, whose `DFL_FPGA_PORT_DMA_UNMAP` reads `arg`, its
    // `argsz` set.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), DFL_FPGA_PORT_DMA_UNMAP, &raw mut arg) }).map(drop)
}

/// `struct udmabuf_create`.
#[repr(C)]
struct UdmabufCreate {
    memfd: u32,
    flags: u32,
    offset: u64,
    size: u64,
}

const _: () = assert!(size_of::<UdmabufCreate>() == 24, "`_IOW`'s size field in `UDMABUF_CREATE`");

/// `UDMABUF_CREATE` of `[offset, offset + size)` of `memfd`, close-on-exec: the dma-buf.
///
/// # Safety
///
/// `dev` is a descriptor of `/dev/udmabuf`: another driver may read the request number as its
/// own and write past the argument.
pub(crate) unsafe fn udmabuf_create(dev: BorrowedFd<'_>, memfd: BorrowedFd<'_>, offset: u64, size: u64) -> io::Result<OwnedFd> {
    let arg = UdmabufCreate {
        memfd: u32::try_from(memfd.as_raw_fd()).map_err(|_| io::Error::from_raw_os_error(libc::EBADF))?,
        flags: UDMABUF_FLAGS_CLOEXEC,
        offset,
        size,
    };
    // SAFETY: `dev` is a `/dev/udmabuf` descriptor (this fn's `# Safety`), whose `UDMABUF_CREATE`
    // reads `arg` and nothing else; `memfd` is open for the call.
    let fd = check(unsafe { libc::ioctl(dev.as_raw_fd(), UDMABUF_CREATE, &raw const arg) })?;
    // SAFETY: a successful `UDMABUF_CREATE` answers a new descriptor this call alone owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Two 32-bit fields as the 64-bit word they share in memory, first at the lower address.
pub(super) fn pair(first: u32, second: u32) -> u64 {
    let (a, b) = (first.to_ne_bytes(), second.to_ne_bytes());
    u64::from_ne_bytes([a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]])
}

/// `UDMABUF_CREATE_LIST` of `items`, each a memfd and the offset and size of its range, in order,
/// close-on-exec.
///
/// # Safety
///
/// As [`udmabuf_create`]: `dev` is a descriptor of `/dev/udmabuf`.
pub(crate) unsafe fn udmabuf_create_list(dev: BorrowedFd<'_>, items: &[(BorrowedFd<'_>, u64, u64)]) -> io::Result<OwnedFd> {
    // `struct udmabuf_create_list` (flags, count), then each `struct udmabuf_create_item`
    // (memfd, a pad, offset, size): 8 bytes, then 24 per item.
    let count = u32::try_from(items.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let mut words = Vec::with_capacity(1 + 3 * items.len());
    words.push(pair(UDMABUF_FLAGS_CLOEXEC, count));
    for (memfd, offset, size) in items {
        let fd = u32::try_from(memfd.as_raw_fd()).map_err(|_| io::Error::from_raw_os_error(libc::EBADF))?;
        words.extend([pair(fd, 0), *offset, *size]);
    }
    // SAFETY: `dev` is a `/dev/udmabuf` descriptor (this fn's `# Safety`), whose
    // `UDMABUF_CREATE_LIST` reads the header and `count` items, which `words` holds; each memfd
    // is open for the call.
    let fd = check(unsafe { libc::ioctl(dev.as_raw_fd(), UDMABUF_CREATE_LIST, words.as_ptr()) })?;
    // SAFETY: a successful `UDMABUF_CREATE_LIST` answers a new descriptor this call alone owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
