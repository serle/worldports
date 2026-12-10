//! The NVMe `ioctl`s `Os` makes on a namespace's character device (`/dev/ngXnY`): its namespace
//! id, and an Identify page, an admin command the kernel routes to the namespace's controller.
//! Each request's structure is the kernel's (v7.0 uapi, `linux/nvme_ioctl.h`), its size checked at
//! compile time.
//!
//! Both are safe on any descriptor: the kernel's ioctl registry gives `'N'` `0x40`–`0x7F` to NVMe
//! alone, so another driver answers `ENOTTY` and touches no memory.

use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd},
};

use super::check;
use worldports::{Cns, IdentifyPage};

/// `NVME_IOCTL_ID`: `_IO('N', 0x40)`.
const NVME_IOCTL_ID: libc::Ioctl = 0x4E40;
/// `NVME_IOCTL_ADMIN_CMD`: `_IOWR('N', 0x41, struct nvme_admin_cmd)`.
const NVME_IOCTL_ADMIN_CMD: libc::Ioctl = 0xC048_4E41;
/// An Identify page's length, as the command's `data_len`.
const PAGE_LEN: u32 = 4096;
const _: () = assert!(PAGE_LEN as usize == IdentifyPage::LEN, "an Identify page is 4096 bytes");
/// NVMe's Identify admin opcode.
const ADMIN_IDENTIFY: u8 = 0x06;

/// `struct nvme_passthru_cmd`, which `struct nvme_admin_cmd` and `struct nvme_uring_cmd` share.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NvmePassthru {
    pub(crate) opcode: u8,
    pub(crate) flags: u8,
    pub(crate) rsvd1: u16,
    pub(crate) nsid: u32,
    pub(crate) cdw2: u32,
    pub(crate) cdw3: u32,
    pub(crate) metadata: u64,
    pub(crate) addr: u64,
    pub(crate) metadata_len: u32,
    pub(crate) data_len: u32,
    pub(crate) cdw10: u32,
    pub(crate) cdw11: u32,
    pub(crate) cdw12: u32,
    pub(crate) cdw13: u32,
    pub(crate) cdw14: u32,
    pub(crate) cdw15: u32,
    pub(crate) timeout_ms: u32,
    /// The command's result (`ioctl`), reserved (`io_uring`).
    pub(crate) result: u32,
}

const _: () = assert!(size_of::<NvmePassthru>() == 72, "struct nvme_passthru_cmd is 72 bytes");

/// The namespace id of the namespace device `fd`; `ENOTTY` from any other descriptor.
pub(crate) fn nvme_ns_id(fd: BorrowedFd<'_>) -> io::Result<u32> {
    // SAFETY: `NVME_IOCTL_ID` takes no argument and writes no memory; a driver other than NVMe's
    // does not answer the number (the module comment).
    let id = check(unsafe { libc::ioctl(fd.as_raw_fd(), NVME_IOCTL_ID) })?;
    Ok(id.cast_unsigned())
}

/// The Identify page `cns` names, of namespace `nsid` (0 for the controller's pages), through the
/// namespace device or controller device `fd`. A status the device answers is an error.
pub(crate) fn nvme_identify(fd: BorrowedFd<'_>, nsid: u32, cns: Cns) -> io::Result<IdentifyPage> {
    let mut page = Box::new([0_u8; IdentifyPage::LEN]);
    let mut cmd = NvmePassthru {
        opcode: ADMIN_IDENTIFY,
        nsid,
        addr: page.as_mut_ptr().addr() as u64,
        data_len: PAGE_LEN,
        cdw10: u32::from(cns.to_raw()),
        ..NvmePassthru::default()
    };
    // SAFETY: `NVME_IOCTL_ADMIN_CMD` reads and writes `cmd`, 72 bytes as its number states, and
    // an Identify writes at most `data_len` bytes to `addr`: `page`, that long, writable and
    // borrowed by nothing else until the call returns. No other driver answers the number.
    match check(unsafe { libc::ioctl(fd.as_raw_fd(), NVME_IOCTL_ADMIN_CMD, &raw mut cmd) })? {
        0 => Ok(IdentifyPage::from_bytes(*page)),
        // A positive answer is the device's NVMe status: the command reached it and failed.
        status => Err(io::Error::other(format!("the device refused Identify: NVMe status {status:#x}"))),
    }
}
