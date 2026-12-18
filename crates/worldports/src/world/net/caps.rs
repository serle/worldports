//! What a card offers, read at run time: its XDP features (netdev netlink), its ring settings
//! and offload features (ethtool netlink), and its devlink ports, e-switch mode and firmware
//! (devlink). Each is a value a part builds with `Default` and fills field by field, so a field
//! added later breaks no part.

use std::{string::String, vec::Vec};

use crate::world::flags::flag_set;

flag_set! {
    /// The XDP actions a driver serves (`enum netdev_xdp_act`).
    #[derive(Default)]
    XdpFeatures(u64) {
        /// `XDP_PASS`, `XDP_DROP`, `XDP_ABORTED` and `XDP_TX` (`NETDEV_XDP_ACT_BASIC`).
        BASIC = 1;
        /// `XDP_REDIRECT` out of this device (`NETDEV_XDP_ACT_REDIRECT`).
        REDIRECT = 2;
        /// Frames redirected to this device are sent (`NETDEV_XDP_ACT_NDO_XMIT`).
        NDO_XMIT = 4;
        /// `AF_XDP` zero-copy (`NETDEV_XDP_ACT_XSK_ZEROCOPY`).
        XSK_ZEROCOPY = 8;
        /// Programs offloaded to the card (`NETDEV_XDP_ACT_HW_OFFLOAD`).
        HW_OFFLOAD = 16;
        /// Frames over several buffers on receive (`NETDEV_XDP_ACT_RX_SG`).
        RX_SG = 32;
        /// Frames over several buffers redirected to this device (`NETDEV_XDP_ACT_NDO_XMIT_SG`).
        NDO_XMIT_SG = 64;
    }
}

flag_set! {
    /// The receive metadata an XDP program can read (`enum netdev_xdp_rx_metadata`).
    #[derive(Default)]
    XdpRxMetadata(u64) {
        /// The card's receive stamp (`NETDEV_XDP_RX_METADATA_TIMESTAMP`).
        TIMESTAMP = 1;
        /// The card's receive hash (`NETDEV_XDP_RX_METADATA_HASH`).
        HASH = 2;
        /// The stripped VLAN tag (`NETDEV_XDP_RX_METADATA_VLAN_TAG`).
        VLAN_TAG = 4;
    }
}

flag_set! {
    /// The `AF_XDP` transmit metadata a driver serves (`enum netdev_xsk_flags`).
    #[derive(Default)]
    XskFeatures(u64) {
        /// A transmit stamp (`NETDEV_XSK_FLAGS_TX_TIMESTAMP`).
        TX_TIMESTAMP = 1;
        /// A checksum the card computes (`NETDEV_XSK_FLAGS_TX_CHECKSUM`).
        TX_CHECKSUM = 2;
        /// A launch time, in order (`NETDEV_XSK_FLAGS_TX_LAUNCH_TIME_FIFO`).
        TX_LAUNCH_TIME_FIFO = 4;
    }
}

/// An interface's XDP and `AF_XDP` features (`NETDEV_CMD_DEV_GET`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct XdpCaps {
    /// The XDP actions the driver serves; empty for a driver without XDP.
    pub actions: XdpFeatures,
    /// The most buffers one zero-copy frame may span; `None` when the kernel did not say.
    pub zc_max_segs: Option<u32>,
    /// The receive metadata an XDP program can read.
    pub rx_metadata: XdpRxMetadata,
    /// The `AF_XDP` transmit metadata the driver serves.
    pub xsk: XskFeatures,
}

/// Whether the card splits a TCP packet's headers from its payload into separate buffers
/// (`ETHTOOL_A_RINGS_TCP_DATA_SPLIT`): what a devmem or `io_uring` zero-copy receive needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TcpDataSplit {
    /// The driver does not say, or chooses per packet.
    #[default]
    Unknown,
    /// Off.
    Disabled,
    /// On.
    Enabled,
}

/// An interface's ring settings (`ETHTOOL_MSG_RINGS_GET`): sizes and maxima, and the receive
/// settings zero-copy depends on. Each is `None` where the driver reports none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EthtoolRings {
    /// The receive ring's entries.
    pub rx: Option<u32>,
    /// The largest receive ring.
    pub rx_max: Option<u32>,
    /// The transmit ring's entries.
    pub tx: Option<u32>,
    /// The largest transmit ring.
    pub tx_max: Option<u32>,
    /// The receive buffer's length in bytes.
    pub rx_buf_len: Option<u32>,
    /// Whether headers and payload land in separate buffers.
    pub tcp_data_split: TcpDataSplit,
    /// The completion entry's size in bytes.
    pub cqe_size: Option<u32>,
    /// Whether descriptors are pushed to the card on transmit.
    pub tx_push: Option<bool>,
    /// Whether descriptors are pushed to the card on receive.
    pub rx_push: Option<bool>,
    /// The packet length from which headers are split: 0 splits every packet.
    pub hds_thresh: Option<u32>,
    /// The largest split threshold the card takes.
    pub hds_thresh_max: Option<u32>,
}

/// One offload feature of an interface (`ETHTOOL_MSG_FEATURES_GET`), by the kernel's name
/// (`rx-checksum`, `tx-tcp-segmentation`, `loopback`, …).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EthtoolFeature {
    /// The kernel's name for it.
    pub name: String,
    /// The card offers it: it can be turned on or off (`hw`).
    pub offered: bool,
    /// It was asked for (`wanted`).
    pub wanted: bool,
    /// It is on (`active`).
    pub active: bool,
    /// It cannot be changed: not offered, or in the kernel's `nochange` set. ethtool prints
    /// it `[fixed]`.
    pub fixed: bool,
}

/// A devlink instance: the bus and device name it is known by (`pci`, `0000:01:00.0`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DevlinkHandle {
    /// The bus, as `pci`.
    pub bus: String,
    /// The device on the bus, as `0000:01:00.0`.
    pub device: String,
}

impl DevlinkHandle {
    /// Returns the instance `device` on `bus`.
    #[must_use]
    pub const fn new(bus: String, device: String) -> Self {
        Self { bus, device }
    }
}

/// What a devlink port stands for (`enum devlink_port_flavour`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PortFlavour {
    /// A port to the wire.
    #[default]
    Physical,
    /// The port to a switch's CPU.
    Cpu,
    /// A port between switches.
    Dsa,
    /// The e-switch's representor of a PCI physical function.
    PciPf,
    /// The e-switch's representor of a PCI virtual function.
    PciVf,
    /// A port with no hardware of its own.
    Virtual,
    /// A port the card has but does not use.
    Unused,
    /// The e-switch's representor of a PCI sub-function.
    PciSf,
    /// A flavour this crate does not know: the kernel's value, or `u16::MAX` for a port whose
    /// driver gave none.
    Other(u16),
}

/// A devlink port (`DEVLINK_CMD_PORT_GET`): its instance and index, what it stands for, and the
/// interface it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DevlinkPort {
    /// The devlink instance the port belongs to.
    pub handle: DevlinkHandle,
    /// The port's index in its instance.
    pub index: u32,
    /// What the port stands for.
    pub flavour: PortFlavour,
    /// The interface the port is, by index, when it is one in this namespace.
    pub ifindex: Option<u32>,
    /// The interface's name, when it is one.
    pub ifname: Option<String>,
    /// The port's number on the card's front panel (a physical port).
    pub number: Option<u32>,
    /// The PCI physical function the port represents (a function's representor).
    pub pf: Option<u16>,
    /// The PCI virtual function the port represents.
    pub vf: Option<u16>,
    /// The controller the function sits on: 0 for this host, another for a host behind a
    /// DPU's e-switch.
    pub controller: Option<u32>,
    /// Whether the function sits on a controller other than this host's.
    pub external: bool,
}

/// A devlink instance's e-switch mode (`DEVLINK_ATTR_ESWITCH_MODE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EswitchMode {
    /// Functions bridged by the card's own logic, without representors.
    #[default]
    Legacy,
    /// Each function has a representor port, and the host programs the switch.
    Switchdev,
    /// A mode this crate does not know: the kernel's value.
    Other(u16),
}

/// One firmware component's version (`DEVLINK_ATTR_INFO_VERSION_*`), by the driver's name
/// (`fw`, `fw.psid`, `fw.app` for the E810's DDP package, …).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DevlinkVersion {
    /// The component's name.
    pub name: String,
    /// Its version, as the driver writes it.
    pub value: String,
}

impl DevlinkVersion {
    /// Returns component `name` at `value`.
    #[must_use]
    pub const fn new(name: String, value: String) -> Self {
        Self { name, value }
    }
}

/// A devlink instance's driver, serials and firmware versions (`DEVLINK_CMD_INFO_GET`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DevlinkInfo {
    /// The driver's name.
    pub driver: String,
    /// The device's serial number, when the driver gives one.
    pub serial: Option<String>,
    /// The board's serial number, when the driver gives one.
    pub board_serial: Option<String>,
    /// Versions of the hardware itself (`fixed`).
    pub fixed: Vec<DevlinkVersion>,
    /// Versions of the firmware running now (`running`).
    pub running: Vec<DevlinkVersion>,
    /// Versions of the firmware in flash, run at the next reset (`stored`).
    pub stored: Vec<DevlinkVersion>,
}

impl DevlinkInfo {
    /// Returns the running version of component `name`, as `fw.app`.
    #[must_use]
    pub fn running_version(&self, name: &str) -> Option<&str> {
        self.running.iter().find(|v| v.name == name).map(|v| v.value.as_str())
    }
}
