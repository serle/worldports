//! The facts `Net` reads about interfaces and devices: each a plain struct of the kernel's fields,
//! with `Default`, so a simulator writes the ones its inventory declares.

use core::time::Duration;
use std::{net::IpAddr, string::String, vec::Vec};

use super::{PhcTime, TimestampFlags};
use crate::WallTime;

/// One network interface, as `getifaddrs(3)` lists it: its link-layer entry and its addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Interface {
    /// The interface's name (`eth0`).
    pub name: String,
    /// Its index, the number `SockOpt::MulticastJoin` takes.
    pub index: u32,
    /// Its `IFF_*` flags (`IFF_UP` is 1, `IFF_LOOPBACK` 8).
    pub flags: u32,
    /// Its hardware address: six bytes for Ethernet, empty for none.
    pub hw_addr: Vec<u8>,
    /// Its IP addresses, each with its prefix length.
    pub addrs: Vec<InterfaceAddr>,
}

/// An IP address of an interface and the length of its network prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InterfaceAddr {
    /// The address.
    pub addr: IpAddr,
    /// The prefix length in bits (24 for a `255.255.255.0` netmask).
    pub prefix: u8,
}

/// An interface's operational state, RFC 2863's (`IFLA_OPERSTATE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OperState {
    /// The driver does not say (`IF_OPER_UNKNOWN`), as the loopback does not.
    #[default]
    Unknown,
    /// A component is missing (`IF_OPER_NOTPRESENT`).
    NotPresent,
    /// Down (`IF_OPER_DOWN`).
    Down,
    /// Down because an interface below it is (`IF_OPER_LOWERLAYERDOWN`).
    LowerLayerDown,
    /// In a test mode (`IF_OPER_TESTING`).
    Testing,
    /// Up but waiting for an event (`IF_OPER_DORMANT`).
    Dormant,
    /// Up (`IF_OPER_UP`).
    Up,
}

impl OperState {
    /// Returns the state the kernel's `IF_OPER_*` number `raw` names: `Unknown` for a number it
    /// does not define.
    #[must_use]
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::NotPresent,
            2 => Self::Down,
            3 => Self::LowerLayerDown,
            4 => Self::Testing,
            5 => Self::Dormant,
            6 => Self::Up,
            _ => Self::Unknown,
        }
    }
}

/// A link's state, as `RTM_GETLINK` answers it, and its speed (`ETHTOOL_GLINKSETTINGS`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// The interface's index.
    pub index: u32,
    /// Its name.
    pub name: String,
    /// Its `IFF_*` flags.
    pub flags: u32,
    /// Its MTU in bytes.
    pub mtu: u32,
    /// Its operational state.
    pub oper_state: OperState,
    /// Whether it has a carrier (`IFLA_CARRIER`).
    pub carrier: bool,
    /// Its hardware address.
    pub hw_addr: Vec<u8>,
    /// Its transmit queue length in packets (`IFLA_TXQLEN`).
    pub txqlen: u32,
    /// Its transmit queues (`IFLA_NUM_TX_QUEUES`).
    pub tx_queues: u32,
    /// Its receive queues (`IFLA_NUM_RX_QUEUES`).
    pub rx_queues: u32,
    /// The largest segment the stack hands the driver to cut (`IFLA_GSO_MAX_SIZE`).
    pub gso_max_size: u32,
    /// The largest packet the stack builds from received segments (`IFLA_GRO_MAX_SIZE`).
    pub gro_max_size: u32,
    /// The kind of a virtual link (`veth`, `bond`, `vlan`): `None` for a card's.
    pub kind: Option<String>,
    /// The device below it, a card's bus address (`0000:01:00.0`): `None` for a virtual link.
    pub parent: Option<String>,
    /// Its speed in Mb/s: `None` while the driver does not know it, or has no link settings.
    pub speed_mbps: Option<u32>,
}

/// The kernel's `struct ethtool_drvinfo`: the driver behind an interface.
///
/// Named after the kernel's struct, an exception to the rule against `Info` in a name: a reader
/// finds it by the name the kernel's documentation uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EthtoolDrvInfo {
    /// The driver's name (`mlx5_core`).
    pub driver: String,
    /// The driver's version.
    pub version: String,
    /// The firmware's version (`26.43.2026 (MT_0000000531)`).
    pub fw_version: String,
    /// The bus address (`0000:01:00.0`).
    pub bus_info: String,
}

/// The kernel's `struct ethtool_channels`: an interface's queue counts, and their maxima.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EthtoolChannels {
    /// The most receive-only queues.
    pub max_rx: u32,
    /// The most transmit-only queues.
    pub max_tx: u32,
    /// The most queues for other purposes (link interrupts).
    pub max_other: u32,
    /// The most queues that both send and receive.
    pub max_combined: u32,
    /// The receive-only queues.
    pub rx_count: u32,
    /// The transmit-only queues.
    pub tx_count: u32,
    /// The queues for other purposes.
    pub other_count: u32,
    /// The queues that both send and receive.
    pub combined_count: u32,
}

/// The kernel's `struct ethtool_ringparam`: an interface's descriptor ring sizes, and their maxima.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EthtoolRingSizes {
    /// The largest receive ring.
    pub rx_max_pending: u32,
    /// The largest receive ring for small buffers.
    pub rx_mini_max_pending: u32,
    /// The largest receive ring for jumbo buffers.
    pub rx_jumbo_max_pending: u32,
    /// The largest transmit ring.
    pub tx_max_pending: u32,
    /// The receive ring's entries.
    pub rx_pending: u32,
    /// The small-buffer receive ring's entries.
    pub rx_mini_pending: u32,
    /// The jumbo receive ring's entries.
    pub rx_jumbo_pending: u32,
    /// The transmit ring's entries.
    pub tx_pending: u32,
}

/// The kernel's `struct ethtool_ts_info`: the stamps an interface can make, and its hardware
/// clock.
///
/// Named after the kernel's struct, an exception to the rule against `Info` in a name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EthtoolTsInfo {
    /// The stamps it can make (`SOF_TIMESTAMPING_*`).
    pub so_timestamping: TimestampFlags,
    /// The index of its hardware clock, `/dev/ptp<index>`: `None` for none.
    pub phc_index: Option<u32>,
    /// The `HWTSTAMP_TX_*` modes it supports, one bit each.
    pub tx_types: u32,
    /// The `HWTSTAMP_FILTER_*` receive filters it supports, one bit each.
    pub rx_filters: u32,
}

/// The RDMA subsystem's settings for the whole system (`RDMA_NLDEV_CMD_SYS_GET`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RdmaSys {
    /// Whether each RDMA device belongs to one network namespace (`exclusive`), rather than to
    /// all (`shared`).
    pub netns_exclusive: bool,
    /// Whether the kernel copies registered memory into a forked child rather than leaving it
    /// unmapped there.
    pub copy_on_fork: bool,
    /// Whether an unprivileged process may use a privileged `Q_Key`.
    pub privileged_qkey: bool,
}

/// One RDMA device (`RDMA_NLDEV_CMD_GET`) and its ports (`RDMA_NLDEV_CMD_PORT_GET`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdmaDev {
    /// The device's index.
    pub index: u32,
    /// Its name (`mlx5_0`).
    pub name: String,
    /// Its protocol (`roce`, `ib`, `iw`), when the driver names it.
    pub protocol: Option<String>,
    /// Its node type (`RDMA_NODE_*`: 1 is a channel adapter).
    pub node_type: u8,
    /// Its node GUID.
    pub node_guid: u64,
    /// Its system image GUID.
    pub sys_image_guid: u64,
    /// Its firmware version, when the driver reports one.
    pub fw_version: Option<String>,
    /// Its ports, by index from 1.
    pub ports: Vec<RdmaPort>,
}

/// One port of an RDMA device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdmaPort {
    /// The port's index, from 1.
    pub index: u32,
    /// Its logical state (`IB_PORT_*`: 4 is active).
    pub state: u8,
    /// Its physical state (5 is link up).
    pub phys_state: u8,
    /// The network interface it carries, by name: `None` when it has none, or the interface
    /// lives in another network namespace.
    pub netdev: Option<String>,
    /// That interface's index.
    pub netdev_index: Option<u32>,
}

/// Which way a network device's queue carries frames (`enum netdev_queue_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QueueType {
    /// A receive queue.
    Rx,
    /// A transmit queue.
    Tx,
}

/// What is bound to one queue of a network device (`NETDEV_CMD_QUEUE_GET`).
///
/// It is the word for a binding's end. The kernel ends an `AF_XDP` socket's binding at the
/// socket's last release, which can come after `close` returns, so a drain polls this until
/// nothing is bound.
///
/// The read says what is bound, not whose: another program binding the queue between a close and
/// the read looks the same as the binding outliving its close. It is safe to wait on only while one
/// program owns the queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueueBindings {
    /// Whether an `AF_XDP` socket's pool is bound (`NETDEV_A_QUEUE_XSK`).
    pub xsk: bool,
    /// The devmem binding's id, when a dma-buf is bound (`NETDEV_A_QUEUE_DMABUF`).
    pub dmabuf: Option<u32>,
    /// Whether an `io_uring` zero-copy receive area is bound (`NETDEV_A_QUEUE_IO_URING`).
    pub io_uring: bool,
}

impl QueueBindings {
    /// Returns the bindings read: an `AF_XDP` pool, a devmem binding's id, an `io_uring` area.
    /// A binding the kernel adds later reads as absent here.
    #[must_use]
    pub const fn new(xsk: bool, dmabuf: Option<u32>, io_uring: bool) -> Self {
        Self { xsk, dmabuf, io_uring }
    }

    /// Whether anything is bound.
    #[must_use]
    pub const fn any(&self) -> bool {
        self.xsk || self.dmabuf.is_some() || self.io_uring
    }
}

/// One queue of a network device, as a dump of `NETDEV_CMD_QUEUE_GET` lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetdevQueue {
    /// The queue's index among the device's queues of its type.
    pub id: u32,
    /// Its type.
    pub kind: QueueType,
    /// The NAPI instance that serves it, when it has one.
    pub napi_id: Option<u32>,
    /// What is bound to it.
    pub bindings: QueueBindings,
}

impl NetdevQueue {
    /// Returns queue `id` of type `kind`, served by NAPI instance `napi_id`, with `bindings`.
    #[must_use]
    pub const fn new(id: u32, kind: QueueType, napi_id: Option<u32>, bindings: QueueBindings) -> Self {
        Self { id, kind, napi_id, bindings }
    }
}

/// An interface's data-centre bridging settings (`RTM_GETDCB`): the IEEE settings a lossless
/// RoCE port needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dcb {
    /// The DCBX mode bits (`DCB_CAP_DCBX_*`: 4 is IEEE, 1 host-managed).
    pub dcbx: u8,
    /// Enhanced transmission selection: `None` when the driver reports none.
    pub ets: Option<DcbEts>,
    /// Priority flow control: `None` when the driver reports none.
    pub pfc: Option<DcbPfc>,
    /// The application priority table.
    pub apps: Vec<DcbApp>,
    /// The selectors trusted to classify a packet, most trusted first (`IEEE_8021QAZ_APP_SEL_DSCP`
    /// is 5, `DCB_APP_SEL_PCP` 255): empty when the driver reports none.
    pub trust: Vec<u8>,
}

/// The kernel's `struct ieee_ets`: how traffic classes share the link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DcbEts {
    /// Whether the port takes its peer's settings.
    pub willing: bool,
    /// The traffic classes the port supports.
    pub ets_cap: u8,
    /// Whether credit-based shaping is on.
    pub cbs: bool,
    /// Each traffic class's share of the transmit bandwidth, in percent.
    pub tc_tx_bw: [u8; 8],
    /// Each traffic class's share of the receive bandwidth, in percent.
    pub tc_rx_bw: [u8; 8],
    /// Each traffic class's selection algorithm (`IEEE_8021QAZ_TSA_*`: 2 is ETS, 0 strict).
    pub tc_tsa: [u8; 8],
    /// Each priority's traffic class.
    pub prio_tc: [u8; 8],
}

/// The kernel's `struct ieee_pfc`: which priorities pause rather than drop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DcbPfc {
    /// The most priorities that can pause at once.
    pub pfc_cap: u8,
    /// The priorities that pause, one bit each.
    pub pfc_en: u8,
    /// Whether the port can send pause frames around MAC security (`mbc`).
    pub mbc: u8,
    /// The pause delay allowance, in bit times.
    pub delay: u16,
}

/// The kernel's `struct dcb_app`: one entry of the application priority table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DcbApp {
    /// What `protocol` selects by (`IEEE_8021QAZ_APP_SEL_*`: 5 is a DSCP value).
    pub selector: u8,
    /// The priority its packets get.
    pub priority: u8,
    /// The protocol, port or DSCP value selected.
    pub protocol: u16,
}

/// A card's hardware clock sampled against the system's wall clock (`PTP_SYS_OFFSET_EXTENDED`):
/// the narrowest of the samples taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhcOffset {
    /// The card's clock at the sample.
    pub phc: PhcTime,
    /// The wall clock at the sample: the middle of the two readings around the card's.
    pub wall: WallTime,
    /// The time between the two wall readings around the card's: the sample's uncertainty.
    pub window: Duration,
}

impl PhcOffset {
    /// Returns the card's clock minus the wall clock, in nanoseconds.
    #[must_use]
    pub fn offset_nanos(&self) -> i128 {
        let phc = i128::from(self.phc.secs) * 1_000_000_000 + i128::from(self.phc.nanos);
        phc - i128::from(self.wall.as_unix_nanos())
    }
}
