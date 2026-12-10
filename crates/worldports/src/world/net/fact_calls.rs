//! `Net`'s reads of interface and device facts, and of a card's hardware clock.

/// Expands to `Net`'s reads of interface and device facts. Each takes the interface's name, and
/// an interface the caller's network namespace cannot see answers `ErrorKind::NotFound`.
macro_rules! fact_calls {
    () => {
        fallible! {
            /// Lists the interfaces and their addresses (`getifaddrs(3)`).
            ///
            /// # Errors
            /// As `getifaddrs(3)`.
            fn interfaces(&self) -> io::Result<Vec<Interface>>;
            /// Returns the index of interface `ifname` (`if_nametoindex(3)`), the number
            /// [`SockOpt::MulticastJoin`] takes.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see.
            fn if_nametoindex(&self, ifname: &str) -> io::Result<u32>;
            /// Returns the state of the link of interface `ifname` (`RTM_GETLINK`), and its speed.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see.
            fn rtnl_getlink(&self, ifname: &str) -> io::Result<Link>;
            /// Returns the driver of interface `ifname` (`ETHTOOL_GDRVINFO`).
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see.
            fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<EthtoolDrvInfo>;
            /// Returns the queue counts of interface `ifname` (`ETHTOOL_GCHANNELS`).
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see; `Unsupported` for a driver
            /// without queue counts, the loopback's.
            fn ethtool_channels(&self, ifname: &str) -> io::Result<EthtoolChannels>;
            /// Returns the ring sizes of interface `ifname` (`ETHTOOL_GRINGPARAM`).
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see; `Unsupported` for a driver
            /// without rings.
            fn ethtool_ringparam(&self, ifname: &str) -> io::Result<EthtoolRingParam>;
            /// Returns the stamps interface `ifname` can make and its hardware clock
            /// (`ETHTOOL_GET_TS_INFO`).
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see.
            fn ethtool_ts_info(&self, ifname: &str) -> io::Result<EthtoolTsInfo>;
            /// Returns the RDMA subsystem's settings (`RDMA_NLDEV_CMD_SYS_GET`).
            ///
            /// # Errors
            /// As the netlink request: `Unsupported` where the kernel has no RDMA core.
            fn rdma_sys_get(&self) -> io::Result<RdmaSys>;
            /// Returns RDMA device `rdma_dev` and its ports (`RDMA_NLDEV_CMD_GET`,
            /// `RDMA_NLDEV_CMD_PORT_GET`).
            ///
            /// # Errors
            /// `NotFound` for a device this namespace cannot see.
            fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev>;
            /// Returns the data-centre bridging settings of interface `ifname` (`RTM_GETDCB`,
            /// `DCB_CMD_IEEE_GET` and `DCB_CMD_GDCBX`).
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see; `Unsupported` for a driver
            /// without DCB.
            fn dcb_get(&self, ifname: &str) -> io::Result<Dcb>;
            /// Opens the hardware clock of interface `ifname`, read-only: the clock
            /// [`Net::ethtool_ts_info`] names.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see, or one with no clock;
            /// `PermissionDenied` for a clock the user cannot read.
            fn phc_open(&self, ifname: &str) -> io::Result<Self::Phc>;
            /// Reads hardware clock `phc` (`clock_gettime(2)` on its dynamic clock id).
            ///
            /// # Errors
            /// As `clock_gettime(2)`.
            fn phc_gettime(&self, phc: &Self::Phc) -> io::Result<PhcTime>;
            /// Samples hardware clock `phc` against the wall clock `samples` times in one call
            /// (`PTP_SYS_OFFSET_EXTENDED`), and answers the narrowest sample.
            ///
            /// # Errors
            /// `InvalidInput` for `samples` 0 or above 25; `Unsupported` for a clock without
            /// extended offsets.
            fn phc_offset(&self, phc: &Self::Phc, samples: u8) -> io::Result<PhcOffset>;
        }
    };
}

pub(super) use fact_calls;
