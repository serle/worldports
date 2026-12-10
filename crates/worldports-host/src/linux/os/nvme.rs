//! The NVMe `ioctl`s `Os` makes on a namespace's character device (`/dev/ngXnY`): its namespace
//! id, and an Identify page, an admin command the kernel routes to the namespace's controller.
//! Each request's structure is the kernel's (v7.0 uapi, `linux/nvme_ioctl.h`), its size checked at
//! compile time.
//!
//! Both are safe on any descriptor: each `ioctl` is sent only to a character device whose major
//! number the kernel lists as NVMe's (`/proc/devices`, read once), and any other descriptor
//! answers `ENOTTY` with no `ioctl` made. The kernel's ioctl registry gives `'N'` `0x40`–`0x7F`
//! to NVMe, but only by convention: a driver that switches on the number alone could act on it,
//! so the device's major, not the number, is what keeps the request from other drivers.

use std::{
    fs, io,
    mem::MaybeUninit,
    os::fd::{AsRawFd, BorrowedFd},
    sync::OnceLock,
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

/// The major numbers of NVMe's character devices: its namespace devices (`nvme-generic`) and its
/// controller devices (`nvme`), as `/proc/devices` lists them; `None` for one not listed.
#[derive(Clone, Copy, Debug)]
struct Majors {
    namespace: Option<u32>,
    controller: Option<u32>,
}

impl Majors {
    /// The majors in `devices`, the text of `/proc/devices`: only its character devices.
    fn of(devices: &str) -> Self {
        let chars = devices.split("Block devices:").next().unwrap_or("");
        let major = |name: &str| {
            chars.lines().find_map(|line| {
                let (n, rest) = line.trim().split_once(' ')?;
                (rest.trim() == name).then(|| n.parse().ok()).flatten()
            })
        };
        Self {
            namespace: major("nvme-generic"),
            controller: major("nvme"),
        }
    }

    /// The majors of this system, read once: no NVMe major when the file cannot be read.
    fn here() -> Self {
        static MAJORS: OnceLock<Majors> = OnceLock::new();
        *MAJORS.get_or_init(|| Self::of(&fs::read_to_string("/proc/devices").unwrap_or_default()))
    }
}

/// `ENOTTY` unless `fd` is a character device of an NVMe major: a namespace device, or with
/// `controller` also a controller device.
fn nvme_device(fd: BorrowedFd<'_>, controller: bool) -> io::Result<()> {
    let mut st = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `st` is a writable `struct stat`, which `fstat` fills on success.
    check(unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) })?;
    // SAFETY: `fstat` succeeded, so it wrote the whole struct.
    let st = unsafe { st.assume_init() };
    let major = libc::major(st.st_rdev);
    let majors = Majors::here();
    let ours = st.st_mode & libc::S_IFMT == libc::S_IFCHR && (majors.namespace == Some(major) || (controller && majors.controller == Some(major)));
    if ours { Ok(()) } else { Err(io::Error::from_raw_os_error(libc::ENOTTY)) }
}

/// The namespace id of the namespace device `fd`; `ENOTTY` from any other descriptor.
pub(crate) fn nvme_ns_id(fd: BorrowedFd<'_>) -> io::Result<u32> {
    nvme_device(fd, false)?;
    // SAFETY: `NVME_IOCTL_ID` takes no argument and writes no memory, and `fd` is an NVMe
    // namespace device, whose driver defines the number.
    let id = check(unsafe { libc::ioctl(fd.as_raw_fd(), NVME_IOCTL_ID) })?;
    Ok(id.cast_unsigned())
}

/// The Identify page `cns` names, of namespace `nsid` (0 for the controller's pages), through the
/// namespace device or controller device `fd`. A status the device answers is an error.
pub(crate) fn nvme_identify(fd: BorrowedFd<'_>, nsid: u32, cns: Cns) -> io::Result<IdentifyPage> {
    nvme_device(fd, true)?;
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
    // borrowed by nothing else until the call returns. `fd` is an NVMe device, whose driver
    // defines the number.
    match check(unsafe { libc::ioctl(fd.as_raw_fd(), NVME_IOCTL_ADMIN_CMD, &raw mut cmd) })? {
        0 => Ok(IdentifyPage::from_bytes(*page)),
        // A positive answer is the device's NVMe status: the command reached it and failed.
        status => Err(io::Error::other(format!("the device refused Identify: NVMe status {status:#x}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, os::fd::AsFd};

    use super::{Majors, nvme_device, nvme_ns_id};

    #[test]
    fn the_majors_are_read_from_the_character_devices_only() {
        let devices = "Character devices:\n  1 mem\n238 nvme-generic\n239 nvme\n\nBlock devices:\n259 blkext\n240 nvme\n";
        let m = Majors::of(devices);
        assert_eq!((m.namespace, m.controller), (Some(238), Some(239)));
        let none = Majors::of("Character devices:\n  1 mem\n\nBlock devices:\n259 nvme\n");
        assert_eq!((none.namespace, none.controller), (None, None));
    }

    #[test]
    #[cfg_attr(miri, ignore = "real system calls")]
    fn a_character_device_of_another_driver_gets_no_ioctl() {
        let null = File::open("/dev/null").expect("/dev/null");
        for controller in [false, true] {
            let answer = nvme_device(null.as_fd(), controller).map_err(|e| e.raw_os_error());
            assert_eq!(answer, Err(Some(libc::ENOTTY)), "a device not of NVMe's majors");
        }
        assert_eq!(nvme_ns_id(null.as_fd()).map_err(|e| e.raw_os_error()), Err(Some(libc::ENOTTY)));
    }
}
