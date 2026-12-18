//! `LibcNet`'s interface and device facts: the kernel's `ENODEV` read as `NotFound`, and a card's
//! clock found through its interface.

use std::{io, os::fd::OwnedFd};

use super::{LibcNet, LibcPhc, LibcReceivedFd};
use crate::Kernel;
use worldports::{Clock, DevmemBinding};

/// The kernel's answer, with an interface or device this namespace cannot see (`ENODEV`) read as
/// `NotFound`, and a kernel without the RDMA core (`EPROTONOSUPPORT`) as `Unsupported`; the
/// kernel's error stays inside.
pub(super) fn seen<T>(answer: io::Result<T>) -> io::Result<T> {
    answer.map_err(|e| match worldports::errno_of(&e) {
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

    /// The binding a bind request answered, its socket owned.
    pub(super) fn devmem_bound(&self, bound: io::Result<(u32, OwnedFd)>) -> io::Result<DevmemBinding<LibcReceivedFd<K>>> {
        let (id, socket) = seen(bound)?;
        Ok(DevmemBinding::new(id, LibcReceivedFd(self.fd(socket))))
    }
}

/// Expands to `LibcNet`'s reads of interface and device facts and of what a card offers: each
/// the kernel's row, told as its call, with `ENODEV` read as `NotFound`.
macro_rules! fact_impls {
    () => {
        #[track_caller]
        fn interfaces(&self) -> io::Result<Vec<Interface>> {
            self.typed::<net_calls::Interfaces, _>(&|_| Ok(()), || self.kernel().getifaddrs())
        }

        #[track_caller]
        fn if_nametoindex(&self, ifname: &str) -> io::Result<u32> {
            self.typed::<net_calls::IfNametoindex, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().if_nametoindex(ifname)))
        }

        #[track_caller]
        fn rtnl_getlink(&self, ifname: &str) -> io::Result<Link> {
            self.typed::<net_calls::RtnlGetlink, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().rtnl_getlink(ifname)))
        }

        #[track_caller]
        fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<EthtoolDrvInfo> {
            self.typed::<net_calls::EthtoolDrvinfo, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_drvinfo(ifname)))
        }

        #[track_caller]
        fn ethtool_channels(&self, ifname: &str) -> io::Result<EthtoolChannels> {
            self.typed::<net_calls::EthtoolChannels, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_channels(ifname)))
        }

        #[track_caller]
        fn ethtool_ring_sizes(&self, ifname: &str) -> io::Result<EthtoolRingSizes> {
            self.typed::<net_calls::EthtoolRingSizes, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_ring_sizes(ifname)))
        }

        #[track_caller]
        fn ethtool_ts_info(&self, ifname: &str) -> io::Result<EthtoolTsInfo> {
            self.typed::<net_calls::EthtoolTsInfo, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_ts_info(ifname)))
        }

        #[track_caller]
        fn rdma_sys_get(&self) -> io::Result<RdmaSys> {
            self.typed::<net_calls::RdmaSysGet, _>(&|_| Ok(()), || seen(self.kernel().rdma_sys_get()))
        }

        #[track_caller]
        fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev> {
            self.typed::<net_calls::RdmaDevGet, _>(&|f| write!(f, "{rdma_dev}"), || seen(self.kernel().rdma_dev_get(rdma_dev)))
        }

        #[track_caller]
        fn netdev_queue_get(&self, ifindex: u32, queue: u32, kind: QueueType) -> io::Result<QueueBindings> {
            self.typed::<net_calls::NetdevQueueGet, _>(&|f| write!(f, "{ifindex} {queue} {kind:?}"), || seen(self.kernel().netdev_queue_get(ifindex, queue, kind)))
        }

        #[track_caller]
        fn netdev_queues(&self, ifindex: u32) -> io::Result<Vec<NetdevQueue>> {
            self.typed::<net_calls::NetdevQueues, _>(&|f| write!(f, "{ifindex}"), || seen(self.kernel().netdev_queues(ifindex)))
        }

        #[track_caller]
        fn dcb_get(&self, ifname: &str) -> io::Result<Dcb> {
            self.typed::<net_calls::DcbGet, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().dcb_get(ifname)))
        }

        #[track_caller]
        fn xdp_features(&self, ifindex: u32) -> io::Result<XdpCaps> {
            self.typed::<net_calls::XdpFeaturesGet, _>(&|f| write!(f, "{ifindex}"), || seen(self.kernel().xdp_features(ifindex)))
        }

        #[track_caller]
        fn ethtool_rings(&self, ifname: &str) -> io::Result<EthtoolRings> {
            self.typed::<net_calls::EthtoolRingsGet, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_rings(ifname)))
        }

        #[track_caller]
        fn ethtool_features(&self, ifname: &str) -> io::Result<Vec<EthtoolFeature>> {
            self.typed::<net_calls::EthtoolFeaturesGet, _>(&|f| write!(f, "{ifname}"), || seen(self.kernel().ethtool_features(ifname)))
        }

        #[track_caller]
        fn devlink_ports(&self) -> io::Result<Vec<DevlinkPort>> {
            self.typed::<net_calls::DevlinkPorts, _>(&|_| Ok(()), || seen(self.kernel().devlink_ports()))
        }

        #[track_caller]
        fn devlink_eswitch_mode(&self, handle: &DevlinkHandle) -> io::Result<EswitchMode> {
            self.typed::<net_calls::DevlinkEswitchMode, _>(&|f| write!(f, "{}/{}", handle.bus, handle.device), || seen(self.kernel().devlink_eswitch_mode(handle)))
        }

        #[track_caller]
        fn devlink_info(&self, handle: &DevlinkHandle) -> io::Result<DevlinkInfo> {
            self.typed::<net_calls::DevlinkInfoGet, _>(&|f| write!(f, "{}/{}", handle.bus, handle.device), || seen(self.kernel().devlink_info(handle)))
        }
    };
}

pub(super) use fact_impls;
