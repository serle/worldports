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
        fn ethtool_ringparam(&self, ifname: &str) -> io::Result<EthtoolRingParam> {
            admit!(self, EthtoolRingparam);
            raw_net::ethtool_ringparam(ifname)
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
        /// `RTM_GETDCB` with `DCB_CMD_GDCBX`, then with `DCB_CMD_IEEE_GET`, for `ifname`.
        #[inline]
        #[track_caller]
        fn dcb_get(&self, ifname: &str) -> io::Result<Dcb> {
            admit!(self, DcbGet);
            raw_net::dcb_get(ifname)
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
