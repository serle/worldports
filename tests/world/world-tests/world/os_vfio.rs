//! The typed requests of a VFIO device and a DFL FPGA, refused by a descriptor that is neither.

use core::num::NonZeroU64;
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

use crate::kernel::counted;
use worldports::{DflIrq, EventfdFlags, VfioDeviceFlags, VfioIrqFlags, World, prelude::*};

/// Makes each request on an eventfd, which answers every one `ENOTTY` before any driver reads it.
pub(crate) fn refused<W: World>(w: &W) {
    let os = w.os();
    let fd = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    // An eventfd has no `ioctl` of its own, so the kernel refuses each request below unread.
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.iommufd_ioas_alloc(&fd) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "iommufd_ioas_alloc");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_bind_iommufd(&fd, &fd) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_bind_iommufd");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_attach_iommufd(&fd, 0) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_attach_iommufd");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_device_info(&fd) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_device_info");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_region_info(&fd, 0) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_region_info");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_irq_info(&fd, 2) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_irq_info");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_set_irqs(&fd, 2, 0, &[Some(&fd), None]) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_set_irqs");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_unmask_irqs(&fd, 0, 0, 1) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_unmask_irqs");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.vfio_device_reset(&fd) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "vfio_device_reset");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.dfl_port_info(&fd) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "dfl_port_info");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.dfl_port_region_info(&fd, 0) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "dfl_port_region_info");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.dfl_port_reset(&fd) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "dfl_port_reset");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.dfl_port_set_irqs(&fd, DflIrq::User, 0, &[Some(&fd), None]) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "dfl_port_set_irqs");
    // SAFETY: refused by the kernel, as above.
    let refused = unsafe { os.dfl_fme_port_pr(&fd, 0, &[0; 8]) };
    assert_eq!(refused.err().and_then(|e| e.raw_os_error()), Some(libc::ENOTTY), "dfl_fme_port_pr");
}

/// `VFIO_GROUP_GET_DEVICE_FD`: `_IO(';', 100 + 6)`.
const VFIO_GROUP_GET_DEVICE_FD: u64 = 0x3B6A;
/// `VFIO_DEVICE_SET_IRQS`.
const VFIO_DEVICE_SET_IRQS: u64 = 0x3B6E;
/// `VFIO_PCI_MSIX_IRQ_INDEX`.
const MSIX: u32 = 2;

/// Opens PCI device `name` of `group`, whose container has an IOMMU set, and reads its shape; its
/// first MSI-X interrupt, raised by the kernel's own loopback, adds one to its eventfd.
pub(crate) fn answers_its_shape(group: &File, name: &OsStr) {
    let host = counted();
    let os = host.os();
    let name = CString::new(name.as_encoded_bytes()).expect("a PCI address");
    // SAFETY: `VFIO_GROUP_GET_DEVICE_FD` reads the name, live for the call.
    let fd = unsafe { libc::ioctl(group.as_raw_fd(), VFIO_GROUP_GET_DEVICE_FD, name.as_ptr()) };
    assert!(fd >= 0, "the group's device: {}", io::Error::last_os_error());
    // SAFETY: the kernel answered a new descriptor, this test's alone.
    let device = os.adopt_fd(unsafe { OwnedFd::from_raw_fd(fd) }).map_err(|e| e.error).expect("adopt_fd");
    // SAFETY: `device` is a VFIO device descriptor, as in every block below.
    let info = unsafe { os.vfio_device_info(&device) }.expect("vfio_device_info");
    assert!(info.flags.contains(VfioDeviceFlags::PCI) && info.regions >= 9 && info.irqs >= 3, "{info:?}");
    let mut bars = 0;
    for region in 0..6 {
        // SAFETY: as above.
        let bar = unsafe { os.vfio_region_info(&device, region) }.expect("vfio_region_info");
        eprintln!("region {region}: {bar:x?}");
        assert!(bar.mappable.iter().all(|r| r.start < r.end && r.end <= bar.size), "{bar:?}");
        bars += usize::from(!bar.mappable.is_empty());
    }
    assert!(bars > 0, "a BAR that can be mapped");
    // SAFETY: as above.
    let msix = unsafe { os.vfio_irq_info(&device, MSIX) }.expect("vfio_irq_info");
    assert!(msix.flags.contains(VfioIrqFlags::EVENTFD) && msix.count > 1, "{msix:?}");
    let fired = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    // SAFETY: as above.
    unsafe { os.vfio_set_irqs(&device, MSIX, 0, &[Some(&fired), None]) }.expect("vfio_set_irqs");
    // `struct vfio_irq_set`: argsz, `DATA_NONE | ACTION_TRIGGER`, index, start, count.
    let raise = [20u32, 1 << 0 | 1 << 5, MSIX, 0, 1];
    // SAFETY: the request reads its five words, live for the call.
    assert_eq!(unsafe { libc::ioctl(fd, VFIO_DEVICE_SET_IRQS, raise.as_ptr()) }, 0, "{}", io::Error::last_os_error());
    assert_eq!(os.eventfd_read(&fired).expect("eventfd_read").map(NonZeroU64::get), Some(1));
    // SAFETY: as above; no eventfds disables the index.
    unsafe { os.vfio_set_irqs(&device, MSIX, 0, &[]) }.expect("the index disabled");
    if info.flags.contains(VfioDeviceFlags::RESET) {
        // SAFETY: as above.
        unsafe { os.vfio_device_reset(&device) }.expect("vfio_device_reset");
    }
}

#[test]
fn a_descriptor_of_no_device_refuses_every_request() {
    refused(&counted());
}
