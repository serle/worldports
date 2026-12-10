//! The values `Net`'s calls take and answer: addresses, the metadata beside a datagram, the
//! timestamps, the socket options and what a socket reports about itself.

use core::time::Duration;
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    vec::Vec,
};

use crate::{WallTime, world::flags::flag_set};

/// A socket's address, whatever its family: every address a socket reports.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NetAddr {
    /// An IPv4 or IPv6 address and port.
    Ip(SocketAddr),
    /// A Unix socket's path.
    Unix(PathBuf),
    /// A Unix socket's abstract name: its bytes after the leading NUL.
    UnixAbstract(Vec<u8>),
    /// A socket with no name: an unbound Unix socket, or one end of a pair.
    Unnamed,
}

/// An IP family: the kind of socket `tcp_socket` makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IpFamily {
    /// IPv4.
    V4,
    /// IPv6.
    V6,
}

/// The ECN codepoint of a datagram: the low two bits of its traffic class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ecn {
    /// Not ECN-capable.
    #[default]
    NotEct,
    /// ECN-capable, codepoint 0.
    Ect0,
    /// ECN-capable, codepoint 1.
    Ect1,
    /// Congestion experienced.
    Ce,
}

impl Ecn {
    /// Returns the codepoint in the low two bits of a traffic class.
    #[must_use]
    pub const fn from_tos(tos: u8) -> Self {
        match tos & 3 {
            0 => Self::NotEct,
            1 => Self::Ect1,
            2 => Self::Ect0,
            _ => Self::Ce,
        }
    }

    /// Returns the codepoint as the low two bits of a traffic class.
    #[must_use]
    pub const fn to_tos(self) -> u8 {
        match self {
            Self::NotEct => 0,
            Self::Ect1 => 1,
            Self::Ect0 => 2,
            Self::Ce => 3,
        }
    }
}

/// What the kernel sends beside a datagram's bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SendMeta {
    /// The destination; `None`: the connected peer.
    pub to: Option<SocketAddr>,
    /// The source address (`IP_PKTINFO`, `IPV6_PKTINFO`).
    pub src: Option<IpAddr>,
    /// The ECN codepoint (the low bits of `IP_TOS`, `IPV6_TCLASS`).
    pub ecn: Ecn,
    /// GSO: send the bytes as datagrams of this size (`UDP_SEGMENT`).
    pub segment: Option<u16>,
}

/// One message to send: its bytes and what goes beside them.
#[derive(Clone, Copy, Debug)]
pub struct SendMsg<'a> {
    /// The bytes.
    pub bytes: &'a [u8],
    /// What goes beside them.
    pub meta: SendMeta,
}

/// A reading of a network card's hardware clock: its seconds and nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PhcTime {
    /// The seconds.
    pub secs: i64,
    /// The nanoseconds within the second.
    pub nanos: u32,
}

/// What arrived beside a datagram's bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecvMeta {
    /// The bytes written into the buffer (a batch's per-message length).
    pub len: usize,
    /// The sender.
    pub from: Option<SocketAddr>,
    /// The address it was sent to (with [`SockOpt::PktInfo`]).
    pub dst: Option<IpAddr>,
    /// The ECN codepoint (with [`SockOpt::RecvTos`]).
    pub ecn: Ecn,
    /// GRO: `len` holds datagrams of this size (with [`SockOpt::UdpGro`]).
    pub stride: Option<u16>,
    /// The datagram was longer than the buffer (`MSG_TRUNC`).
    pub truncated: bool,
    /// The kernel's receive stamp, a wall-clock reading.
    pub software_stamp: Option<WallTime>,
    /// The card's receive stamp (with `Timestamping(RX_HARDWARE | RAW_HARDWARE)`).
    pub hardware_stamp: Option<PhcTime>,
}

/// One message to receive into: its buffer, and what arrived beside it.
#[derive(Debug)]
pub struct RecvMsg<'a> {
    /// Where the bytes go.
    pub buf: &'a mut [u8],
    /// What arrived beside them, filled by the receive.
    pub meta: RecvMeta,
}

impl<'a> RecvMsg<'a> {
    /// Returns a message to receive into `buf`.
    #[must_use]
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, meta: RecvMeta::default() }
    }
}

/// A transmit timestamp, read from a socket's error queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TxStamp {
    /// The send's number (with `OPT_ID`).
    pub id: Option<u32>,
    /// The kernel's stamp (with `TX_SOFTWARE`), a wall-clock reading.
    pub software: Option<WallTime>,
    /// The card's stamp (with `TX_HARDWARE | RAW_HARDWARE`).
    pub hardware: Option<PhcTime>,
}

flag_set! {
    /// `SO_TIMESTAMPING`'s flags, the ones a program sets.
    #[derive(Default)]
    TimestampFlags(u32) {
        /// Generate a stamp on the card when a packet is sent.
        TX_HARDWARE = 1;
        /// Generate a stamp in the kernel when a packet is sent.
        TX_SOFTWARE = 1 << 1;
        /// Generate a stamp on the card when a packet arrives.
        RX_HARDWARE = 1 << 2;
        /// Generate a stamp in the kernel when a packet arrives.
        RX_SOFTWARE = 1 << 3;
        /// Report the kernel's stamps.
        SOFTWARE = 1 << 4;
        /// Report the card's raw clock.
        RAW_HARDWARE = 1 << 6;
        /// Number each send, so a `TxStamp` names the send it is for.
        OPT_ID = 1 << 7;
        /// The error queue carries the stamp only, not the packet.
        OPT_TSONLY = 1 << 11;
    }
}

/// Path MTU discovery on a socket (`IP_MTU_DISCOVER`, `IPV6_MTU_DISCOVER`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MtuDiscover {
    /// Never fragment: a datagram over the path MTU is refused (`IP_PMTUDISC_DO`).
    Do,
    /// Fragment as needed (`IP_PMTUDISC_DONT`).
    Dont,
    /// Never fragment, and ignore the path MTU (`IP_PMTUDISC_PROBE`).
    Probe,
}

/// A socket option: one typed value per option, so a wrong-sized argument is unrepresentable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SockOpt {
    /// `TCP_NODELAY`.
    NoDelay(bool),
    /// `SO_REUSEADDR`.
    ReuseAddr(bool),
    /// `SO_REUSEPORT`.
    ReusePort(bool),
    /// `SO_BROADCAST`.
    Broadcast(bool),
    /// `SO_RCVBUF`, in bytes.
    RecvBuffer(usize),
    /// `SO_SNDBUF`, in bytes.
    SendBuffer(usize),
    /// `SO_KEEPALIVE` on, with the idle time before the first probe (`TCP_KEEPIDLE`); `None`: off.
    KeepAlive(Option<Duration>),
    /// The time between probes (`TCP_KEEPINTVL`).
    KeepAliveInterval(Duration),
    /// The probes before the connection fails (`TCP_KEEPCNT`).
    KeepAliveCount(u32),
    /// How long sent data may stay unacknowledged before the connection fails (`TCP_USER_TIMEOUT`).
    TcpUserTimeout(Duration),
    /// `SO_BUSY_POLL`.
    BusyPoll(Duration),
    /// `SO_PREFER_BUSY_POLL`.
    PreferBusyPoll(bool),
    /// `SO_TIMESTAMPING`.
    Timestamping(TimestampFlags),
    /// The traffic class sent (`IP_TOS`, `IPV6_TCLASS`).
    Tos(u8),
    /// Report each datagram's traffic class (`IP_RECVTOS`, `IPV6_RECVTCLASS`).
    RecvTos(bool),
    /// Report each datagram's destination address (`IP_PKTINFO`, `IPV6_RECVPKTINFO`).
    PktInfo(bool),
    /// The unicast hop limit (`IP_TTL`, `IPV6_UNICAST_HOPS`).
    Ttl(u32),
    /// Path MTU discovery.
    MtuDiscover(MtuDiscover),
    /// Join a multicast group on the interface of this index (`if_nametoindex`).
    MulticastJoin {
        /// The group.
        group: IpAddr,
        /// The interface's index.
        interface: u32,
    },
    /// Leave a multicast group.
    MulticastLeave {
        /// The group.
        group: IpAddr,
        /// The interface's index.
        interface: u32,
    },
    /// Loop multicast sends back to this host (`IP_MULTICAST_LOOP`).
    MulticastLoop(bool),
    /// The multicast hop limit (`IP_MULTICAST_TTL`, `IPV6_MULTICAST_HOPS`).
    MulticastTtl(u32),
    /// GSO's segment size for every send (`UDP_SEGMENT`).
    UdpSegment(u16),
    /// Coalesce arriving datagrams (`UDP_GRO`).
    UdpGro(bool),
}

/// A TCP connection's state, as `TCP_INFO` reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TcpInfo {
    /// The connection's state (`TCP_ESTABLISHED` is 1).
    pub state: u8,
    /// The smoothed round-trip time.
    pub rtt: Duration,
    /// The round-trip time's variance.
    pub rtt_var: Duration,
    /// The segments retransmitted over the connection's life.
    pub retransmits: u32,
    /// The segments sent and not yet acknowledged.
    pub unacked: u32,
}

/// What a socket reports about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SockInfo {
    /// `TCP_INFO`, for a TCP socket.
    pub tcp: Option<TcpInfo>,
    /// The receive queue's busy-poll id (`SO_INCOMING_NAPI_ID`).
    pub napi_id: Option<u32>,
    /// The CPU that last received (`SO_INCOMING_CPU`).
    pub incoming_cpu: Option<u32>,
}

/// Which directions `shutdown` closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shutdown {
    /// No more receiving.
    Read,
    /// No more sending: the peer reads the end of the stream.
    Write,
    /// Both.
    Both,
}

/// A socket's kind (`SO_TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SocketKind {
    /// A byte stream (`SOCK_STREAM`).
    Stream,
    /// Datagrams (`SOCK_DGRAM`).
    Datagram,
    /// Ordered, reliable datagrams (`SOCK_SEQPACKET`).
    Seqpacket,
}

/// A socket's domain (`SO_DOMAIN`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SocketDomain {
    /// IPv4 (`AF_INET`).
    Inet,
    /// IPv6 (`AF_INET6`).
    Inet6,
    /// Unix (`AF_UNIX`).
    Unix,
    /// Another: the kernel's number.
    Other(i32),
}

/// Counts a `Net` keeps for the whole process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NetStats {
    /// Name lookups abandoned at their deadline that the C library still runs. Each is freed
    /// once it ends; one that never ends (a kernel that did not start it) is counted for good.
    pub resolve_leaks: u64,
}
