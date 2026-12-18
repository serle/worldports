//! A polled ring's bounds: the operations it runs, and whether a file is on a drive with poll
//! queues, read from sysfs.

use std::{format, io, path::Path, string::String};

use super::RingCore;
use crate::{
    Kernel,
    os::{LibcOs, process::read_proc},
};
use worldports::{Clock, OpKind, RingIssuer, Statx};

/// `S_IFMT` and the file types a polled read may name.
const S_IFMT: u16 = 0o170_000;
const S_IFCHR: u16 = 0o020_000;
const S_IFBLK: u16 = 0o060_000;
const S_IFREG: u16 = 0o100_000;

/// Whether a polled ring runs `kind`: the kernel refuses every other opcode of this ring's with
/// `EINVAL`, in its completion.
#[inline]
pub(super) const fn runs_polled<I: RingIssuer>(kind: &OpKind<'_, I>) -> bool {
    matches!(
        kind,
        OpKind::Nop
            | OpKind::Read { .. }
            | OpKind::Write { .. }
            | OpKind::ReadFixed { .. }
            | OpKind::WriteFixed { .. }
            | OpKind::NvmeRead { .. }
            | OpKind::NvmeWrite { .. }
            | OpKind::NvmeFlush { .. }
            | OpKind::NvmeRaw { .. }
    )
}

impl<K: Kernel> RingCore<K> {
    /// Whether the program's own enters poll the device: a polled ring with no submission thread,
    /// which would poll it instead.
    #[inline]
    pub(super) const fn polls_itself(&self) -> bool {
        self.io_poll && !self.sq_poll
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// Whether the file `st` describes is on a drive with poll queues. A file on no drive, or one
    /// sysfs does not show, is not.
    pub(super) fn polls(&self, st: &Statx) -> bool {
        match st.mode & S_IFMT {
            S_IFBLK => self.drive_polls(st.rdev),
            S_IFREG => self.drive_polls(st.dev),
            S_IFCHR => self.namespace_polls(st.rdev),
            _ => false,
        }
    }

    /// Whether block device `major:minor` has poll queues; a partition's queue is its drive's.
    fn drive_polls(&self, (major, minor): (u32, u32)) -> bool {
        let at = format!("/sys/dev/block/{major}:{minor}");
        self.io_poll_at(&format!("{at}/queue")).or_else(|_| self.io_poll_at(&format!("{at}/../queue"))).unwrap_or(false)
    }

    /// Whether the NVMe namespace of character device `major:minor` (`ngXnY`) has poll queues:
    /// its block device `nvmeXnY` shares its queues.
    fn namespace_polls(&self, (major, minor): (u32, u32)) -> bool {
        let Ok(uevent) = read_proc(&self.kernel, Path::new(&format!("/sys/dev/char/{major}:{minor}/uevent"))) else {
            return false;
        };
        namespace_of(&String::from_utf8_lossy(&uevent)).is_some_and(|name| self.io_poll_at(&format!("/sys/class/block/nvme{name}/queue")).unwrap_or(false))
    }

    /// Reads `io_poll` of the queue directory `queue`.
    fn io_poll_at(&self, queue: &str) -> io::Result<bool> {
        Ok(read_proc(&self.kernel, Path::new(&format!("{queue}/io_poll")))?.trim_ascii() == b"1")
    }
}

/// The `XnY` of an NVMe namespace's character device, from its `uevent`'s `DEVNAME=ngXnY`.
fn namespace_of(uevent: &str) -> Option<&str> {
    uevent.lines().find_map(|line| line.strip_prefix("DEVNAME=ng"))
}

#[cfg(test)]
mod tests {
    use super::namespace_of;

    #[test]
    fn a_namespace_is_read_from_its_character_devices_name() {
        assert_eq!(namespace_of("MAJOR=238\nMINOR=1\nDEVNAME=ng0n1\n"), Some("0n1"));
        assert_eq!(namespace_of("MAJOR=1\nMINOR=5\nDEVNAME=zero\nDEVMODE=0666\n"), None);
    }
}
