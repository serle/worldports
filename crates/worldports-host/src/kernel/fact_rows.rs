//! `Kernel`'s rows for interface and device facts, and a card's hardware clock.

/// Expands to `Kernel`'s rows for interface and device facts. The ethtool rows make one
/// `ioctl(SIOCETHTOOL)` on a socket of their own; the netlink rows one request on a netlink socket
/// of their own and read its replies.
macro_rules! fact_rows {
    () => {
        /// `getifaddrs(3)`, grouped by interface. A C library call, not a system call.
        #[inline]
        #[track_caller]
        fn getifaddrs(&self) -> io::Result<Vec<Interface>> {
            admit!(self, Getifaddrs);
            raw_net::getifaddrs()
        }
        /// `if_nametoindex(3)`. A C library call, not a system call.
        #[inline]
        #[track_caller]
        fn if_nametoindex(&self, ifname: &str) -> io::Result<u32> {
            admit!(self, IfNametoindex);
            raw_net::if_nametoindex(ifname)
        }
        /// `RTM_GETLINK` for `ifname`, then `ETHTOOL_GLINKSETTINGS` for its speed.
        #[inline]
        #[track_caller]
        fn rtnl_getlink(&self, ifname: &str) -> io::Result<Link> {
            admit!(self, RtnlGetlink);
            raw_net::rtnl_getlink(ifname)
        }
        /// `ioctl(SIOCETHTOOL, ETHTOOL_GDRVINFO)` on `ifname`.
        #[inline]
        #[track_caller]
        fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<EthtoolDrvInfo> {
            admit!(self, EthtoolDrvinfo);
            raw_net::ethtool_drvinfo(ifname)
        }
        /// `ioctl(SIOCETHTOOL, ETHTOOL_GCHANNELS)` on `ifname`.
        #[inline]
        #[track_caller]
        fn ethtool_channels(&self, ifname: &str) -> io::Result<EthtoolChannels> {
            admit!(self, EthtoolChannels);
            raw_net::ethtool_channels(ifname)
        }
        /// `ioctl(SIOCETHTOOL, ETHTOOL_GRINGPARAM)` on `ifname`.
        #[inline]
        #[track_caller]
        fn ethtool_ring_sizes(&self, ifname: &str) -> io::Result<EthtoolRingSizes> {
            admit!(self, EthtoolRingSizes);
            raw_net::ethtool_ring_sizes(ifname)
        }
        /// `ioctl(SIOCETHTOOL, ETHTOOL_GET_TS_INFO)` on `ifname`.
        #[inline]
        #[track_caller]
        fn ethtool_ts_info(&self, ifname: &str) -> io::Result<EthtoolTsInfo> {
            admit!(self, EthtoolTsInfo);
            raw_net::ethtool_ts_info(ifname)
        }
        /// `RDMA_NLDEV_CMD_SYS_GET` on a `NETLINK_RDMA` socket.
        #[inline]
        #[track_caller]
        fn rdma_sys_get(&self) -> io::Result<RdmaSys> {
            admit!(self, RdmaSysGet);
            raw_net::rdma_sys_get()
        }
        /// `RDMA_NLDEV_CMD_GET` dumped for the device named `rdma_dev`, then
        /// `RDMA_NLDEV_CMD_PORT_GET` dumped for its ports: `ENODEV` for none of that name.
        #[inline]
        #[track_caller]
        fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev> {
            admit!(self, RdmaDevGet);
            raw_net::rdma_dev_get(rdma_dev)
        }
        /// `NETDEV_CMD_QUEUE_GET` for one queue, on a generic-netlink socket; the netdev family's
        /// id is looked up by the first request and kept.
        #[inline]
        #[track_caller]
        fn netdev_queue_get(&self, ifindex: u32, queue: u32, kind: QueueType) -> io::Result<QueueBindings> {
            admit!(self, NetdevQueueGet);
            raw_net::netdev_queue_get(ifindex, queue, kind)
        }
        /// `NETDEV_CMD_QUEUE_GET` dumped for one interface.
        #[inline]
        #[track_caller]
        fn netdev_queues(&self, ifindex: u32) -> io::Result<Vec<NetdevQueue>> {
            admit!(self, NetdevQueues);
            raw_net::netdev_queues(ifindex)
        }
        /// `RTM_GETDCB` with `DCB_CMD_GDCBX`, then with `DCB_CMD_IEEE_GET`, for `ifname`.
        #[inline]
        #[track_caller]
        fn dcb_get(&self, ifname: &str) -> io::Result<Dcb> {
            admit!(self, DcbGet);
            raw_net::dcb_get(ifname)
        }
        /// `NETDEV_CMD_DEV_GET` for one interface, on a generic-netlink socket.
        #[inline]
        #[track_caller]
        fn xdp_features(&self, ifindex: u32) -> io::Result<XdpCaps> {
            admit!(self, XdpFeaturesGet);
            raw_net::xdp_features(ifindex)
        }
        /// `ETHTOOL_MSG_RINGS_GET` for `ifname`; the ethtool family's id is looked up by the
        /// first request and kept.
        #[inline]
        #[track_caller]
        fn ethtool_rings(&self, ifname: &str) -> io::Result<EthtoolRings> {
            admit!(self, EthtoolRingsGet);
            raw_net::ethtool_rings(ifname)
        }
        /// `ETHTOOL_MSG_FEATURES_GET` for `ifname`, with verbose bitsets.
        #[inline]
        #[track_caller]
        fn ethtool_features(&self, ifname: &str) -> io::Result<Vec<EthtoolFeature>> {
            admit!(self, EthtoolFeaturesGet);
            raw_net::ethtool_features(ifname)
        }
        /// `DEVLINK_CMD_PORT_GET` dumped; the devlink family's id is looked up by the first
        /// request and kept, `EOPNOTSUPP` for a kernel without it.
        #[inline]
        #[track_caller]
        fn devlink_ports(&self) -> io::Result<Vec<DevlinkPort>> {
            admit!(self, DevlinkPorts);
            raw_net::devlink_ports()
        }
        /// `DEVLINK_CMD_ESWITCH_GET` for `handle`: `EPERM` without `CAP_NET_ADMIN`.
        #[inline]
        #[track_caller]
        fn devlink_eswitch_mode(&self, handle: &DevlinkHandle) -> io::Result<EswitchMode> {
            admit!(self, DevlinkEswitchMode);
            raw_net::devlink_eswitch_mode(handle)
        }
        /// `DEVLINK_CMD_INFO_GET` for `handle`.
        #[inline]
        #[track_caller]
        fn devlink_info(&self, handle: &DevlinkHandle) -> io::Result<DevlinkInfo> {
            admit!(self, DevlinkInfoGet);
            raw_net::devlink_info(handle)
        }
        /// `open(2)` of `/dev/ptp<index>`, read-only.
        #[inline]
        #[track_caller]
        fn phc_open(&self, index: u32) -> io::Result<OwnedFd> {
            admit!(self, PhcOpen);
            raw_net::phc_open(index)
        }
        /// `clock_gettime(2)` on the dynamic clock of `fd`.
        #[inline]
        #[track_caller]
        fn phc_gettime(&self, fd: BorrowedFd<'_>) -> io::Result<PhcTime> {
            admit!(self, PhcGettime);
            raw_net::phc_gettime(fd)
        }
        /// `ioctl(PTP_SYS_OFFSET_EXTENDED)` on `fd`, `samples` samples against `CLOCK_REALTIME`.
        ///
        /// # Safety
        ///
        /// `fd` is a PTP clock's descriptor: another driver may read the request as its own.
        #[inline]
        #[track_caller]
        unsafe fn phc_offset(&self, fd: BorrowedFd<'_>, samples: u8) -> io::Result<PhcOffset> {
            admit!(self, PhcOffset);
            // SAFETY: the caller's contract, passed on.
            unsafe { raw_net::phc_offset(fd, samples) }
        }
    };
}

pub(super) use fact_rows;
