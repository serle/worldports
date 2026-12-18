//! The typed requests of a device handed to user space: a VFIO device bound to an IOMMUFD context,
//! its regions and interrupts, and a DFL FPGA's port and management engine. Each request's
//! structure is the kernel's (v7.0 uapi), its size checked at compile time.

use core::{iter, ops::Range};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd},
    vec,
    vec::Vec,
};

use super::{check, ioctl::size32};
use worldports::{DeviceRegion, DflIrq, DflPortInfo, RegionFlags, VfioDeviceFlags, VfioDeviceInfo, VfioIrqFlags, VfioIrqInfo};

/// `IOMMU_IOAS_ALLOC`: `_IO(';', 0x81)`.
const IOMMU_IOAS_ALLOC: libc::Ioctl = 0x3B81;
/// `VFIO_DEVICE_GET_INFO`: `_IO(';', 100 + 7)`.
const VFIO_DEVICE_GET_INFO: libc::Ioctl = 0x3B6B;
/// `VFIO_DEVICE_GET_REGION_INFO`: `_IO(';', 100 + 8)`.
const VFIO_DEVICE_GET_REGION_INFO: libc::Ioctl = 0x3B6C;
/// `VFIO_DEVICE_GET_IRQ_INFO`: `_IO(';', 100 + 9)`.
const VFIO_DEVICE_GET_IRQ_INFO: libc::Ioctl = 0x3B6D;
/// `VFIO_DEVICE_SET_IRQS`: `_IO(';', 100 + 10)`.
const VFIO_DEVICE_SET_IRQS: libc::Ioctl = 0x3B6E;
/// `VFIO_DEVICE_RESET`: `_IO(';', 100 + 11)`.
const VFIO_DEVICE_RESET: libc::Ioctl = 0x3B6F;
/// `VFIO_DEVICE_BIND_IOMMUFD`: `_IO(';', 100 + 18)`.
const VFIO_DEVICE_BIND_IOMMUFD: libc::Ioctl = 0x3B76;
/// `VFIO_DEVICE_ATTACH_IOMMUFD_PT`: `_IO(';', 100 + 19)`.
const VFIO_DEVICE_ATTACH_IOMMUFD_PT: libc::Ioctl = 0x3B77;
/// `DFL_FPGA_PORT_RESET`: `_IO(0xB6, 0x40 + 0)`.
const DFL_FPGA_PORT_RESET: libc::Ioctl = 0xB640;
/// `DFL_FPGA_PORT_GET_INFO`: `_IO(0xB6, 0x40 + 1)`.
const DFL_FPGA_PORT_GET_INFO: libc::Ioctl = 0xB641;
/// `DFL_FPGA_PORT_GET_REGION_INFO`: `_IO(0xB6, 0x40 + 2)`.
const DFL_FPGA_PORT_GET_REGION_INFO: libc::Ioctl = 0xB642;
/// `DFL_FPGA_PORT_ERR_SET_IRQ`: `_IOW(0xB6, 0x40 + 6, struct dfl_fpga_irq_set)`, an 8-byte header.
const DFL_FPGA_PORT_ERR_SET_IRQ: libc::Ioctl = 0x4008_B646;
/// `DFL_FPGA_PORT_UINT_SET_IRQ`: `_IOW(0xB6, 0x40 + 8, struct dfl_fpga_irq_set)`.
const DFL_FPGA_PORT_UINT_SET_IRQ: libc::Ioctl = 0x4008_B648;
/// `DFL_FPGA_FME_PORT_PR`: `_IO(0xB6, 0x80 + 0)`.
const DFL_FPGA_FME_PORT_PR: libc::Ioctl = 0xB680;

/// `VFIO_REGION_INFO_FLAG_CAPS`.
const REGION_CAPS: u32 = 1 << 3;
/// `VFIO_REGION_INFO_CAP_SPARSE_MMAP`.
const CAP_SPARSE_MMAP: u16 = 1;
/// `VFIO_IRQ_SET_DATA_NONE`.
const IRQ_DATA_NONE: u32 = 1 << 0;
/// `VFIO_IRQ_SET_DATA_EVENTFD`.
const IRQ_DATA_EVENTFD: u32 = 1 << 2;
/// `VFIO_IRQ_SET_ACTION_UNMASK`.
const IRQ_ACTION_UNMASK: u32 = 1 << 4;
/// `VFIO_IRQ_SET_ACTION_TRIGGER`.
const IRQ_ACTION_TRIGGER: u32 = 1 << 5;

/// `struct dfl_fpga_fme_port_pr`.
#[repr(C)]
struct PortPr {
    argsz: u32,
    flags: u32,
    port_id: u32,
    buffer_size: u32,
    buffer_address: u64,
}

const _: () = assert!(size_of::<PortPr>() == 24);

/// The bytes of `struct vfio_region_info` before its capabilities, and of
/// `struct dfl_fpga_port_region_info`: the two agree but for the fourth word.
const REGION_INFO: usize = 32;

/// Makes request `request` of `fd` with the words of `arg`: the kernel's answer.
///
/// # Safety
///
/// `fd` belongs to the driver `request` is of, and `request` reads and writes no more than `arg`
/// holds.
unsafe fn ask(fd: BorrowedFd<'_>, request: libc::Ioctl, arg: &mut [u32]) -> io::Result<()> {
    // SAFETY: the caller's contract: the driver stays inside `arg`, live and writable here.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), request, arg.as_mut_ptr()) }).map(drop)
}

/// Makes request `request`, which takes no argument, of `fd`.
///
/// # Safety
///
/// `fd` belongs to the driver `request` is of.
unsafe fn ask_bare(fd: BorrowedFd<'_>, request: libc::Ioctl) -> io::Result<()> {
    // SAFETY: the caller's contract: the driver's own request, which reads no argument.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), request, 0) }).map(drop)
}

/// `IOMMU_IOAS_ALLOC`: the new IOAS's id.
///
/// # Safety
///
/// `iommufd` is a `/dev/iommu` descriptor.
pub(crate) unsafe fn iommufd_ioas_alloc(iommufd: BorrowedFd<'_>) -> io::Result<u32> {
    // `struct iommu_ioas_alloc`: size, flags, out_ioas_id.
    let mut arg = [size32::<[u32; 3]>(), 0, 0];
    // SAFETY: the caller's contract; the request reads and writes its three words.
    unsafe { ask(iommufd, IOMMU_IOAS_ALLOC, &mut arg) }?;
    Ok(arg[2])
}

/// `VFIO_DEVICE_BIND_IOMMUFD`: the device's id in the context.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_bind_iommufd(device: BorrowedFd<'_>, iommufd: BorrowedFd<'_>) -> io::Result<u32> {
    // `struct vfio_device_bind_iommufd` without its token: argsz, flags, iommufd, out_devid.
    let mut arg = [size32::<[u32; 4]>(), 0, iommufd.as_raw_fd().cast_unsigned(), 0];
    // SAFETY: the caller's contract; with no token flag the request stays inside `argsz`.
    unsafe { ask(device, VFIO_DEVICE_BIND_IOMMUFD, &mut arg) }?;
    Ok(arg[3])
}

/// `VFIO_DEVICE_ATTACH_IOMMUFD_PT`: the id attached.
///
/// # Safety
///
/// `device` is a VFIO device descriptor, and its access to what is mapped there is the caller's.
pub(crate) unsafe fn vfio_attach_iommufd(device: BorrowedFd<'_>, pt_id: u32) -> io::Result<u32> {
    // `struct vfio_device_attach_iommufd_pt` without its PASID: argsz, flags, pt_id.
    let mut arg = [size32::<[u32; 3]>(), 0, pt_id];
    // SAFETY: the caller's contract; with no PASID flag the request stays inside `argsz`.
    unsafe { ask(device, VFIO_DEVICE_ATTACH_IOMMUFD_PT, &mut arg) }?;
    Ok(arg[2])
}

/// `VFIO_DEVICE_GET_INFO`.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_device_info(device: BorrowedFd<'_>) -> io::Result<VfioDeviceInfo> {
    // `struct vfio_device_info` without its capabilities: argsz, flags, num_regions, num_irqs.
    let mut arg = [size32::<[u32; 4]>(), 0, 0, 0];
    // SAFETY: the caller's contract; the request writes no more than `argsz`.
    unsafe { ask(device, VFIO_DEVICE_GET_INFO, &mut arg) }?;
    let mut info = VfioDeviceInfo::default();
    (info.flags, info.regions, info.irqs) = (VfioDeviceFlags::from_bits_retain(arg[1]), arg[2], arg[3]);
    Ok(info)
}

/// `VFIO_DEVICE_GET_REGION_INFO` of region `region`, with its sparse map.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_region_info(device: BorrowedFd<'_>, region: u32) -> io::Result<DeviceRegion> {
    let mut arg = vec![0u32; REGION_INFO / 4];
    (arg[0], arg[2]) = (size32::<[u32; REGION_INFO / 4]>(), region);
    // SAFETY: the caller's contract; the request writes no more than `argsz`, which `arg` holds.
    unsafe { ask(device, VFIO_DEVICE_GET_REGION_INFO, &mut arg) }?;
    let needed = arg[0];
    if arg[1] & REGION_CAPS != 0 && needed as usize > REGION_INFO {
        arg.clear();
        arg.resize((needed as usize).div_ceil(4), 0);
        (arg[0], arg[2]) = (needed, region);
        // SAFETY: as above, with room for `needed` bytes.
        unsafe { ask(device, VFIO_DEVICE_GET_REGION_INFO, &mut arg) }?;
    }
    let sparse = (arg[1] & REGION_CAPS != 0).then(|| sparse_areas(&arg)).flatten();
    Ok(region_of(&arg, sparse))
}

/// The region `struct vfio_region_info`'s (or the DFL port's) words `arg` describe, mappable over
/// `sparse` where the driver listed areas.
fn region_of(arg: &[u32], sparse: Option<Vec<Range<u64>>>) -> DeviceRegion {
    let mut region = DeviceRegion::default();
    // The capability bit describes the answer, not the region.
    region.flags = RegionFlags::from_bits_retain(arg[1] & !REGION_CAPS);
    (region.size, region.offset) = (word64(arg, 4).unwrap_or(0), word64(arg, 6).unwrap_or(0));
    if region.flags.contains(RegionFlags::MMAP) && region.size > 0 {
        region.mappable = sparse.unwrap_or_else(|| iter::once(0..region.size).collect());
    }
    region
}

/// The 64-bit field at 32-bit word `at`, in the machine's order.
fn word64(arg: &[u32], at: usize) -> Option<u64> {
    let [a, b] = *arg.get(at..at + 2)?.first_chunk::<2>()?;
    let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a.to_ne_bytes(), b.to_ne_bytes());
    Some(u64::from_ne_bytes([a0, a1, a2, a3, b0, b1, b2, b3]))
}

/// The areas of the `VFIO_REGION_INFO_CAP_SPARSE_MMAP` capability in a region's answer; `None`
/// without one. A chain that points backwards or past the answer ends there.
fn sparse_areas(arg: &[u32]) -> Option<Vec<Range<u64>>> {
    // `cap_offset`, then at each capability `struct vfio_info_cap_header`: id and version (16 bits
    // each), next, every offset in bytes from the answer's start.
    let mut at = *arg.get(3)? as usize / 4;
    while at >= REGION_INFO / 4 {
        let [id, _version] = *arg.get(at)?.to_ne_bytes().as_chunks::<2>().0 else { return None };
        if u16::from_ne_bytes(id) == CAP_SPARSE_MMAP {
            let areas = *arg.get(at + 2)? as usize;
            let area = |n: usize| {
                let start = word64(arg, at + 4 + 4 * n)?;
                Some(start..start.checked_add(word64(arg, at + 6 + 4 * n)?)?)
            };
            return Some((0..areas).map_while(area).filter(|r| !r.is_empty()).collect());
        }
        let next = *arg.get(at + 1)? as usize / 4;
        if next <= at {
            return None;
        }
        at = next;
    }
    None
}

/// `VFIO_DEVICE_GET_IRQ_INFO` of index `index`.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_irq_info(device: BorrowedFd<'_>, index: u32) -> io::Result<VfioIrqInfo> {
    // `struct vfio_irq_info`: argsz, flags, index, count.
    let mut arg = [size32::<[u32; 4]>(), 0, index, 0];
    // SAFETY: the caller's contract; the request reads and writes its four words.
    unsafe { ask(device, VFIO_DEVICE_GET_IRQ_INFO, &mut arg) }?;
    let mut info = VfioIrqInfo::default();
    (info.flags, info.count) = (VfioIrqFlags::from_bits_retain(arg[1]), arg[3]);
    Ok(info)
}

/// The numbers of `eventfds` as the kernel reads them, -1 for an interrupt to stop.
fn numbers<'a>(eventfds: &'a [Option<BorrowedFd<'_>>]) -> impl Iterator<Item = u32> + 'a {
    eventfds.iter().map(|fd| fd.map_or(-1, |fd| fd.as_raw_fd()).cast_unsigned())
}

/// `eventfds`' count, as the requests hold it.
fn count_of(eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<u32> {
    u32::try_from(eventfds.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// `VFIO_DEVICE_SET_IRQS`: `eventfds` as the triggers of interrupts `start..` of `index`, none to
/// disable the index.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_set_irqs(device: BorrowedFd<'_>, index: u32, start: u32, eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<()> {
    let count = count_of(eventfds)?;
    let data = if eventfds.is_empty() { IRQ_DATA_NONE } else { IRQ_DATA_EVENTFD };
    let argsz = count.checked_add(5).and_then(|n| n.checked_mul(4)).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
    // `struct vfio_irq_set`: argsz, flags, index, start, count, then the numbers.
    let mut arg = vec![argsz, data | IRQ_ACTION_TRIGGER, index, start, count];
    arg.extend(numbers(eventfds));
    // SAFETY: the caller's contract; the request reads `argsz` bytes, which `arg` holds.
    unsafe { ask(device, VFIO_DEVICE_SET_IRQS, &mut arg) }
}

/// `VFIO_DEVICE_SET_IRQS` with `ACTION_UNMASK`.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_unmask_irqs(device: BorrowedFd<'_>, index: u32, start: u32, count: u32) -> io::Result<()> {
    let mut arg = [size32::<[u32; 5]>(), IRQ_DATA_NONE | IRQ_ACTION_UNMASK, index, start, count];
    // SAFETY: the caller's contract; with no data the request reads its five words.
    unsafe { ask(device, VFIO_DEVICE_SET_IRQS, &mut arg) }
}

/// `VFIO_DEVICE_RESET`.
///
/// # Safety
///
/// `device` is a VFIO device descriptor.
pub(crate) unsafe fn vfio_device_reset(device: BorrowedFd<'_>) -> io::Result<()> {
    // SAFETY: the caller's contract.
    unsafe { ask_bare(device, VFIO_DEVICE_RESET) }
}

/// `DFL_FPGA_PORT_GET_INFO`.
///
/// # Safety
///
/// `port` is a DFL port descriptor.
pub(crate) unsafe fn dfl_port_info(port: BorrowedFd<'_>) -> io::Result<DflPortInfo> {
    // `struct dfl_fpga_port_info`: argsz, flags, num_regions, num_umsgs.
    let mut arg = [size32::<[u32; 4]>(), 0, 0, 0];
    // SAFETY: the caller's contract; the request reads and writes its four words.
    unsafe { ask(port, DFL_FPGA_PORT_GET_INFO, &mut arg) }?;
    let mut info = DflPortInfo::default();
    (info.regions, info.umsgs) = (arg[2], arg[3]);
    Ok(info)
}

/// `DFL_FPGA_PORT_GET_REGION_INFO` of region `region`.
///
/// # Safety
///
/// `port` is a DFL port descriptor.
pub(crate) unsafe fn dfl_port_region_info(port: BorrowedFd<'_>, region: u32) -> io::Result<DeviceRegion> {
    let mut arg = [0u32; REGION_INFO / 4];
    (arg[0], arg[2]) = (size32::<[u32; REGION_INFO / 4]>(), region);
    // SAFETY: the caller's contract; the request reads and writes its eight words.
    unsafe { ask(port, DFL_FPGA_PORT_GET_REGION_INFO, &mut arg) }?;
    Ok(region_of(&arg, None))
}

/// `DFL_FPGA_PORT_RESET`.
///
/// # Safety
///
/// `port` is a DFL port descriptor.
pub(crate) unsafe fn dfl_port_reset(port: BorrowedFd<'_>) -> io::Result<()> {
    // SAFETY: the caller's contract.
    unsafe { ask_bare(port, DFL_FPGA_PORT_RESET) }
}

/// `DFL_FPGA_PORT_UINT_SET_IRQ` or `DFL_FPGA_PORT_ERR_SET_IRQ`.
///
/// # Safety
///
/// `port` is a DFL port descriptor.
pub(crate) unsafe fn dfl_port_set_irqs(port: BorrowedFd<'_>, irq: DflIrq, start: u32, eventfds: &[Option<BorrowedFd<'_>>]) -> io::Result<()> {
    let request = match irq {
        DflIrq::User => DFL_FPGA_PORT_UINT_SET_IRQ,
        DflIrq::Error => DFL_FPGA_PORT_ERR_SET_IRQ,
    };
    // `struct dfl_fpga_irq_set`: start, count, then the numbers.
    let mut arg = vec![start, count_of(eventfds)?];
    arg.extend(numbers(eventfds));
    // SAFETY: the caller's contract; the request reads `count` numbers past its header, which
    // `arg` holds.
    unsafe { ask(port, request, &mut arg) }
}

/// `DFL_FPGA_FME_PORT_PR` of `image` into port `port_id`.
///
/// # Safety
///
/// `fme` is a DFL management engine descriptor.
pub(crate) unsafe fn dfl_fme_port_pr(fme: BorrowedFd<'_>, port_id: u32, image: &[u8]) -> io::Result<()> {
    let arg = PortPr {
        argsz: size32::<PortPr>(),
        flags: 0,
        port_id,
        buffer_size: u32::try_from(image.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a bitstream past 4 GiB"))?,
        buffer_address: image.as_ptr().expose_provenance() as u64,
    };
    // SAFETY: the caller's contract; the request reads `arg` and copies `image`, live for the call.
    check(unsafe { libc::ioctl(fme.as_raw_fd(), DFL_FPGA_FME_PORT_PR, &raw const arg) }).map(drop)
}

#[cfg(test)]
mod tests {
    use worldports::RegionFlags;

    use super::{region_of, sparse_areas};

    /// A region's answer of 64 KiB with a capability chain from byte 32: one capability of
    /// another kind, then a sparse map of two areas around one page.
    fn answer() -> Vec<u32> {
        let mut arg = vec![96, 0b1111, 4, 32, 0x1_0000, 0, 0, 0x400];
        arg.extend([u32::from_ne_bytes([2, 0, 1, 0]), 48, 0, 0]);
        arg.extend([u32::from_ne_bytes([1, 0, 1, 0]), 0, 2, 0]);
        arg.extend([0, 0, 0x2000, 0, 0x3000, 0, 0xD000, 0]);
        arg
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn a_region_is_mappable_around_the_pages_the_driver_keeps() {
        let arg = answer();
        let region = region_of(&arg, sparse_areas(&arg));
        assert_eq!((region.size, region.offset), (0x1_0000, 0x400 << 32));
        assert_eq!(region.flags, RegionFlags::READ | RegionFlags::WRITE | RegionFlags::MMAP);
        assert_eq!(region.mappable, [0..0x2000, 0x3000..0x1_0000]);
    }

    #[test]
    fn a_chain_that_loops_or_leaves_the_answer_ends() {
        let mut arg = answer();
        arg[9] = 32;
        assert_eq!(sparse_areas(&arg), None);
        arg[9] = 4096;
        assert_eq!(sparse_areas(&arg), None);
    }

    #[test]
    fn a_count_past_the_answer_gives_only_the_areas_in_it() {
        let mut arg = answer();
        arg[14] = u32::MAX;
        assert_eq!(sparse_areas(&arg).map(|a| a.len()), Some(2));
    }

    #[test]
    fn a_region_that_cannot_be_mapped_has_no_mappable_part() {
        let mut arg = answer();
        arg[1] = 0b0011;
        assert!(region_of(&arg, None).mappable.is_empty());
    }
}
