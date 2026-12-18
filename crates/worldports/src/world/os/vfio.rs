//! What a device handed to user space says of itself: a VFIO device's and a DFL FPGA port's
//! regions and interrupts.

use core::ops::Range;
use std::vec::Vec;

use crate::world::flags::flag_set;

flag_set! {
    /// What a VFIO device is and can do (`VFIO_DEVICE_GET_INFO`'s `flags`).
    #[derive(Default)]
    VfioDeviceFlags(u32) {
        /// `Os::vfio_device_reset` resets it (`VFIO_DEVICE_FLAGS_RESET`).
        RESET = 1 << 0;
        /// A PCI device: regions 0 to 5 are its BARs, interrupt index 2 its MSI-X vectors
        /// (`VFIO_DEVICE_FLAGS_PCI`).
        PCI = 1 << 1;
        /// A platform device (`VFIO_DEVICE_FLAGS_PLATFORM`).
        PLATFORM = 1 << 2;
        /// A CDX device (`VFIO_DEVICE_FLAGS_CDX`).
        CDX = 1 << 8;
    }
}

flag_set! {
    /// What a device region allows (`VFIO_REGION_INFO_FLAG_*` and `DFL_PORT_REGION_*`, whose bits
    /// agree).
    #[derive(Default)]
    RegionFlags(u32) {
        /// It can be read.
        READ = 1 << 0;
        /// It can be written.
        WRITE = 1 << 1;
        /// It can be mapped: [`DeviceRegion::mappable`] says where.
        MMAP = 1 << 2;
    }
}

flag_set! {
    /// How an interrupt index of a VFIO device behaves (`VFIO_IRQ_INFO_*`).
    #[derive(Default)]
    VfioIrqFlags(u32) {
        /// It can signal an eventfd.
        EVENTFD = 1 << 0;
        /// It can be masked and unmasked.
        MASKABLE = 1 << 1;
        /// It is masked as it signals, and signals again only after `Os::vfio_unmask_irqs`.
        AUTOMASKED = 1 << 2;
        /// Its eventfds are set together: adding one means disabling the index first.
        NORESIZE = 1 << 3;
    }
}

/// A VFIO device's shape (`VFIO_DEVICE_GET_INFO`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct VfioDeviceInfo {
    /// What it is and can do.
    pub flags: VfioDeviceFlags,
    /// One more than its highest region index.
    pub regions: u32,
    /// One more than its highest interrupt index.
    pub irqs: u32,
}

/// One region of a device (a PCI BAR, an accelerator's registers), as `Os::vfio_region_info` and
/// `Os::dfl_port_region_info` answer it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeviceRegion {
    /// What it allows.
    pub flags: RegionFlags,
    /// Its size in bytes; 0 for a region the device does not have.
    pub size: u64,
    /// Where it starts in the device's descriptor: the offset `Os::mmap_file` maps it from.
    pub offset: u64,
    /// The parts that can be mapped, as offsets in the region: the whole of it, or what is left
    /// around the pages the driver keeps (an MSI-X table), or none.
    pub mappable: Vec<Range<u64>>,
}

/// One interrupt index of a VFIO device (`VFIO_DEVICE_GET_IRQ_INFO`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct VfioIrqInfo {
    /// How it behaves.
    pub flags: VfioIrqFlags,
    /// How many interrupts it has; 0 for an index the device does not have.
    pub count: u32,
}

/// A DFL FPGA port's shape (`DFL_FPGA_PORT_GET_INFO`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DflPortInfo {
    /// How many regions it has.
    pub regions: u32,
    /// How many user messages it was given.
    pub umsgs: u32,
}

/// Which of a DFL FPGA port's interrupts `Os::dfl_port_set_irqs` sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DflIrq {
    /// The accelerator's own (`DFL_FPGA_PORT_UINT_SET_IRQ`).
    User,
    /// The port's error report (`DFL_FPGA_PORT_ERR_SET_IRQ`).
    Error,
}
