//! `Net`'s reads of what a card offers: its XDP features, its ring settings and offload
//! features, and its devlink ports, e-switch mode and firmware.

/// Expands to `Net`'s capability reads. Each answers `Unsupported` on a part that does not serve
/// it, and a kernel without the netlink family answers `Unsupported` too.
macro_rules! caps_calls {
    () => {
        fallible! {
            /// Returns the XDP and `AF_XDP` features of the interface with index `ifindex`
            /// (`NETDEV_CMD_DEV_GET`): whether zero-copy `AF_XDP` is served, and the metadata a
            /// program can read and a send can ask for.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see. A netlink refusal: the code
            /// is read with [`errno_of`](crate::errno_of), and the kernel's words, when it gives
            /// any, are a [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
            fn xdp_features(&self, ifindex: u32) -> io::Result<XdpCaps>;
            /// Returns the ring settings of interface `ifname` (`ETHTOOL_MSG_RINGS_GET`),
            /// header split and its threshold among them: [`Net::ethtool_ring_sizes`]'s sizes and
            /// what the old interface cannot read.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see; `Unsupported` (`EOPNOTSUPP`)
            /// for a driver that reports no rings. A netlink refusal: the code is read with
            /// [`errno_of`](crate::errno_of), and the kernel's words, when it gives any, are a
            /// [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
            fn ethtool_rings(&self, ifname: &str) -> io::Result<EthtoolRings>;
            /// Returns the offload features of interface `ifname` (`ETHTOOL_MSG_FEATURES_GET`),
            /// each by the kernel's name: offered, wanted, on, and fixed.
            ///
            /// # Errors
            /// `NotFound` for an interface this namespace cannot see. A netlink refusal: the code
            /// is read with [`errno_of`](crate::errno_of), and the kernel's words, when it gives
            /// any, are a [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
            fn ethtool_features(&self, ifname: &str) -> io::Result<Vec<EthtoolFeature>>;
            /// Lists the devlink ports of every devlink instance this namespace sees
            /// (`DEVLINK_CMD_PORT_GET`, dumped): which interface each is, and what it stands for.
            /// A machine with no devlink driver lists none.
            ///
            /// # Errors
            /// `Unsupported` for a kernel without devlink. A netlink refusal: the code is read
            /// with [`errno_of`](crate::errno_of), and the kernel's words, when it gives any, are
            /// a [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
            fn devlink_ports(&self) -> io::Result<Vec<DevlinkPort>>;
            /// Returns the e-switch mode of devlink instance `handle` (`DEVLINK_CMD_ESWITCH_GET`).
            ///
            /// # Errors
            /// `PermissionDenied` (`EPERM`) without `CAP_NET_ADMIN`: the kernel asks it for this
            /// read; `NotFound` (`ENODEV`) for an instance this namespace cannot see;
            /// `Unsupported` (`EOPNOTSUPP`) for a driver without an e-switch. A netlink refusal:
            /// the code is read with [`errno_of`](crate::errno_of), and the kernel's words, when
            /// it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
            fn devlink_eswitch_mode(&self, handle: &DevlinkHandle) -> io::Result<EswitchMode>;
            /// Returns the driver, serials and firmware versions of devlink instance `handle`
            /// (`DEVLINK_CMD_INFO_GET`).
            ///
            /// # Errors
            /// `NotFound` (`ENODEV`) for an instance this namespace cannot see; `Unsupported`
            /// (`EOPNOTSUPP`) for a driver that reports nothing. A netlink refusal: the code is
            /// read with [`errno_of`](crate::errno_of), and the kernel's words, when it gives any,
            /// are a [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
            fn devlink_info(&self, handle: &DevlinkHandle) -> io::Result<DevlinkInfo>;
        }
    };
}

pub(super) use caps_calls;
