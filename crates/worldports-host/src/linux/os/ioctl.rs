//! The typed `ioctl`s `Os` makes: `PAGEMAP_SCAN` on the caller's own page tables, and the device
//! control requests of IOMMUFD (`/dev/iommu`) and a DFL FPGA port (`/dev/dfl-port.N`). Each
//! request's structure is the kernel's (v7.0 uapi), its size checked at compile time.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{mem::size_of, ops::Range};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, BorrowedFd},
    string::String,
    vec,
    vec::Vec,
};

use super::{check, owned};
use worldports::{DrvInfo, IoasMapFlags, IommuOption, IovaRanges, PageCategories, PageRegion, PageScan, PageScanReport};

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
const fn size32<T>() -> u32 {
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

/// `SIOCETHTOOL`.
const SIOCETHTOOL: libc::c_ulong = 0x8946;
/// `ETHTOOL_GDRVINFO`.
const ETHTOOL_GDRVINFO: u32 = 0x3;
/// The kernel's `struct ethtool_drvinfo`.
#[repr(C)]
struct EthtoolDrvinfo {
    cmd: u32,
    driver: [u8; 32],
    version: [u8; 32],
    fw_version: [u8; 32],
    bus_info: [u8; 32],
    erom_version: [u8; 32],
    reserved2: [u8; 12],
    n_priv_flags: u32,
    n_stats: u32,
    testinfo_len: u32,
    eedump_len: u32,
    regdump_len: u32,
}
/// The kernel's `struct ifreq` with `ifr_data`.
#[repr(C)]
struct IfreqData {
    name: [u8; 16],
    data: *mut EthtoolDrvinfo,
    pad: [u8; 16],
}

/// A NUL-padded string as text.
fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).into_owned()
}
/// `ioctl(SIOCETHTOOL, ETHTOOL_GDRVINFO)` on `ifname`.
pub(crate) fn ethtool_drvinfo(ifname: &str) -> io::Result<DrvInfo> {
    if ifname.len() >= 16 || ifname.is_empty() {
        return Err(io::Error::from_raw_os_error(libc::ENODEV));
    }
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    let s = unsafe { owned(fd) }?;
    let mut info = EthtoolDrvinfo {
        cmd: ETHTOOL_GDRVINFO,
        driver: [0; 32],
        version: [0; 32],
        fw_version: [0; 32],
        bus_info: [0; 32],
        erom_version: [0; 32],
        reserved2: [0; 12],
        n_priv_flags: 0,
        n_stats: 0,
        testinfo_len: 0,
        eedump_len: 0,
        regdump_len: 0,
    };
    let mut req = IfreqData {
        name: [0; 16],
        data: &raw mut info,
        pad: [0; 16],
    };
    req.name[..ifname.len()].copy_from_slice(ifname.as_bytes());
    // SAFETY: `req` is a live `ifreq` whose data points to `info`, both writable for the call.
    check(unsafe { libc::ioctl(s.as_raw_fd(), SIOCETHTOOL, &raw mut req) })?;
    Ok(DrvInfo {
        driver: text(&info.driver),
        version: text(&info.version),
        fw_version: text(&info.fw_version),
        bus_info: text(&info.bus_info),
    })
}
