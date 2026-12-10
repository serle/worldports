//! `LibcNet`'s interface and device facts: the kernel's `ENODEV` read as `NotFound`, and a card's
//! clock found through its interface.

use std::io;

use super::{LibcNet, LibcPhc};
use crate::Kernel;
use worldports::Clock;

/// The kernel's answer, with an interface or device this namespace cannot see (`ENODEV`) read as
/// `NotFound`, and a kernel without the RDMA core (`EPROTONOSUPPORT`) as `Unsupported`; the
/// kernel's error stays inside.
pub(super) fn seen<T>(answer: io::Result<T>) -> io::Result<T> {
    answer.map_err(|e| match e.raw_os_error() {
        Some(libc::ENODEV) => io::Error::new(io::ErrorKind::NotFound, e),
        Some(libc::EPROTONOSUPPORT) => io::Error::new(io::ErrorKind::Unsupported, e),
        _ => e,
    })
}

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// Opens the hardware clock `ethtool_ts_info` names for `ifname`.
    pub(super) fn phc_opened(&self, ifname: &str) -> io::Result<LibcPhc<K>> {
        let info = seen(self.kernel().ethtool_ts_info(ifname))?;
        let index = info.phc_index.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the interface has no hardware clock"))?;
        Ok(LibcPhc(self.fd(self.kernel().phc_open(index)?)))
    }
}
