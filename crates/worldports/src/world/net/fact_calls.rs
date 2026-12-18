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
            /// A netlink refusal: the code is read with [`errno_of`](crate::errno_of), and the
            /// kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
            /// inside.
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
            fn ethtool_ring_sizes(&self, ifname: &str) -> io::Result<EthtoolRingSizes>;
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
            /// A netlink refusal: the code is read with [`errno_of`](crate::errno_of), and the
            /// kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
            /// inside.
            fn rdma_sys_get(&self) -> io::Result<RdmaSys>;
            /// Returns RDMA device `rdma_dev` and its ports (`RDMA_NLDEV_CMD_GET`,
            /// `RDMA_NLDEV_CMD_PORT_GET`).
            ///
            /// # Errors
            /// `NotFound` for a device this namespace cannot see.
            /// A netlink refusal: the code is read with [`errno_of`](crate::errno_of), and the
            /// kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
            /// inside.
            fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev>;
            /// Returns what is bound to queue `queue` of type `kind` on the interface with index
            /// `ifindex` (`NETDEV_CMD_QUEUE_GET`): an `AF_XDP` socket, a devmem binding, an `io_uring`
            /// zero-copy area.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see; `InvalidInput` for a queue
            /// past the interface's count of that type.
            /// A netlink refusal: the code is read with [`errno_of`](crate::errno_of), and the
            /// kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
            /// inside.
            fn netdev_queue_get(&self, ifindex: u32, queue: u32, kind: QueueType) -> io::Result<QueueBindings>;
            /// Lists the queues of the interface with index `ifindex` and what is bound to each
            /// (`NETDEV_CMD_QUEUE_GET`, dumped): its receive queues, then its transmit queues.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see.
            /// A netlink refusal: the code is read with [`errno_of`](crate::errno_of), and the
            /// kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
            /// inside.
            fn netdev_queues(&self, ifindex: u32) -> io::Result<Vec<NetdevQueue>>;
            /// Returns the data-centre bridging settings of interface `ifname` (`RTM_GETDCB`,
            /// `DCB_CMD_IEEE_GET` and `DCB_CMD_GDCBX`).
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see; `Unsupported` for a driver
            /// without DCB.
            /// A netlink refusal: the code is read with [`errno_of`](crate::errno_of), and the
            /// kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
            /// inside.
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
