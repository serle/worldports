//! The VFIO and IOMMUFD requests a device's reach needs beyond the IOAS map: a type 1 container's
//! DMA map and unmap, an IOMMUFD map of a file, and a VFIO device's region exported as a dma-buf.
//! Each request's structure is the kernel's (v7.0 uapi), its size checked at compile time.

use core::ops::Range;
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    vec::Vec,
};

use super::{
    check,
    ioctl::{pair, size32},
};
use worldports::{IoasMapFlags, VfioDmaFlags};

/// `VFIO_IOMMU_MAP_DMA`: `_IO(VFIO_TYPE ';', VFIO_BASE 100 + 13)`.
const VFIO_IOMMU_MAP_DMA: libc::Ioctl = 0x3B71;
/// `VFIO_IOMMU_UNMAP_DMA`: `_IO(';', 100 + 14)`.
const VFIO_IOMMU_UNMAP_DMA: libc::Ioctl = 0x3B72;
/// `VFIO_DEVICE_FEATURE`: `_IO(';', 100 + 17)`.
const VFIO_DEVICE_FEATURE: libc::Ioctl = 0x3B75;
/// `IOMMU_IOAS_MAP_FILE`: `_IO(';', 0x8f)`.
const IOMMU_IOAS_MAP_FILE: libc::Ioctl = 0x3B8F;
/// `VFIO_DEVICE_FEATURE_GET`.
const FEATURE_GET: u32 = 1 << 16;
/// `VFIO_DEVICE_FEATURE_DMA_BUF`.
const FEATURE_DMA_BUF: u32 = 11;

/// `struct vfio_iommu_type1_dma_map`.
#[repr(C)]
struct DmaMap {
    argsz: u32,
    flags: u32,
    vaddr: u64,
    iova: u64,
    size: u64,
}

/// `struct vfio_iommu_type1_dma_unmap`, with no bitmap.
#[repr(C)]
struct DmaUnmap {
    argsz: u32,
    flags: u32,
    iova: u64,
    size: u64,
}

/// `struct iommu_ioas_map_file`.
#[repr(C)]
struct IoasMapFile {
    size: u32,
    flags: u32,
    ioas_id: u32,
    fd: i32,
    start: u64,
    length: u64,
    iova: u64,
}

const _: () = {
    assert!(size_of::<DmaMap>() == 32);
    assert!(size_of::<DmaUnmap>() == 24);
    assert!(size_of::<IoasMapFile>() == 40);
};

/// `VFIO_IOMMU_MAP_DMA` of `[vaddr, vaddr + size)` at `iova`.
///
/// # Safety
///
/// `fd` is a VFIO container (`/dev/vfio/vfio`): another driver would read the request as its own.
/// While the range stays mapped writable a device may write it at any moment, which the caller
/// keeps apart from Rust references.
pub(crate) unsafe fn vfio_map_dma(fd: BorrowedFd<'_>, vaddr: usize, size: u64, iova: u64, flags: VfioDmaFlags) -> io::Result<()> {
    // Another bit (`VFIO_DMA_MAP_FLAG_VADDR`: re-point a live map) is no new map, which is all
    // this call's contract covers.
    if flags.bits() & !(VfioDmaFlags::READ | VfioDmaFlags::WRITE).bits() != 0 {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let arg = DmaMap {
        argsz: size32::<DmaMap>(),
        flags: flags.bits(),
        vaddr: vaddr as u64,
        iova,
        size,
    };
    // SAFETY: `fd` is a VFIO container, whose `VFIO_IOMMU_MAP_DMA` reads `arg`, its size set; the
    // device's later access to the range is the caller's (this fn's `# Safety`).
    check(unsafe { libc::ioctl(fd.as_raw_fd(), VFIO_IOMMU_MAP_DMA, &raw const arg) }).map(drop)
}

/// `VFIO_IOMMU_UNMAP_DMA` of `[iova, iova + size)`: the bytes unmapped.
///
/// # Safety
///
/// As [`vfio_map_dma`]: `fd` is a VFIO container.
pub(crate) unsafe fn vfio_unmap_dma(fd: BorrowedFd<'_>, iova: u64, size: u64) -> io::Result<u64> {
    let mut arg = DmaUnmap {
        argsz: size32::<DmaUnmap>(),
        flags: 0,
        iova,
        size,
    };
    // SAFETY: `fd` is a VFIO container, whose `VFIO_IOMMU_UNMAP_DMA` reads `arg` and writes its
    // `size`; no bitmap is asked for, so it reads nothing past it.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), VFIO_IOMMU_UNMAP_DMA, &raw mut arg) })?;
    Ok(arg.size)
}

/// `IOMMU_IOAS_MAP_FILE` of `[start, start + length)` of `file` into `ioas_id`: the IOVA it
/// landed at.
///
/// # Safety
///
/// `fd` is an IOMMUFD descriptor: another driver would read the request as its own. While the
/// range stays mapped writable a device may write the file's pages at any moment.
pub(crate) unsafe fn iommufd_map_file(fd: BorrowedFd<'_>, ioas_id: u32, file: BorrowedFd<'_>, start: u64, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
    let mut arg = IoasMapFile {
        size: size32::<IoasMapFile>(),
        flags: flags.bits(),
        ioas_id,
        fd: file.as_raw_fd(),
        start,
        length,
        iova,
    };
    // SAFETY: `fd` is an IOMMUFD descriptor, whose `IOMMU_IOAS_MAP_FILE` reads `arg` and writes
    // its `iova`; `file` is a live descriptor the kernel takes its own reference to.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), IOMMU_IOAS_MAP_FILE, &raw mut arg) })?;
    Ok(arg.iova)
}

/// `VFIO_DEVICE_FEATURE` `GET` of `VFIO_DEVICE_FEATURE_DMA_BUF`: `ranges` of region `region`
/// as a dma-buf, read-write and close-on-exec.
///
/// # Safety
///
/// `fd` is a VFIO device descriptor: another driver would read the request as its own.
pub(crate) unsafe fn vfio_device_dma_buf(fd: BorrowedFd<'_>, region: u32, ranges: &[Range<u64>]) -> io::Result<OwnedFd> {
    // `struct vfio_device_feature` (argsz, flags), then `struct vfio_device_feature_dma_buf`
    // (region_index, open_flags, flags, nr_ranges) and its ranges (offset, length), in 64-bit
    // words.
    let einval = || io::Error::from_raw_os_error(libc::EINVAL);
    let nr = u32::try_from(ranges.len()).map_err(|_| einval())?;
    let argsz = u32::try_from((3 + 2 * ranges.len()) * 8).map_err(|_| einval())?;
    let open_flags = (libc::O_RDWR | libc::O_CLOEXEC).cast_unsigned();
    let mut words = Vec::with_capacity(3 + 2 * ranges.len());
    words.extend([pair(argsz, FEATURE_GET | FEATURE_DMA_BUF), pair(region, open_flags), pair(0, nr)]);
    for r in ranges {
        words.extend([r.start, r.end.checked_sub(r.start).ok_or_else(einval)?]);
    }
    // SAFETY: `fd` is a VFIO device, whose `VFIO_DEVICE_FEATURE` reads `argsz` bytes of `words`,
    // which holds exactly that many.
    let n = check(unsafe { libc::ioctl(fd.as_raw_fd(), VFIO_DEVICE_FEATURE, words.as_mut_ptr()) })?;
    // SAFETY: a `GET` of `DMA_BUF` answers a new descriptor, the caller's alone.
    Ok(unsafe { OwnedFd::from_raw_fd(n) })
}
