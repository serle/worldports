//! The values `Net`'s calls take and answer: addresses, the metadata beside a datagram, the
//! timestamps, the socket options and what a socket reports about itself.

use core::time::Duration;
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    vec::Vec,
};

use crate::{Pid, WallTime, world::flags::flag_set};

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
    /// How the kernel takes the bytes.
    pub flags: SendFlags,
}

flag_set! {
    /// How the kernel takes a send's bytes.
    #[derive(Default)]
    SendFlags(u32) {
        /// Send from the caller's pages without copying them (`MSG_ZEROCOPY`, on a socket with
        /// [`SockOpt::ZeroCopy`] on): the kernel holds the pages until the error queue reports
        /// the send done ([`TxReport::ZeroCopyDone`]). Bytes written there before that report may
        /// be the ones sent, whatever they then hold; the pages themselves stay valid, held by
        /// the kernel.
        ///
        /// On a socket without [`SockOpt::ZeroCopy`] the kernel ignores the flag: it copies the
        /// bytes and no report ever comes, so a caller that waits for one waits for good. The
        /// kernel numbers each message it takes (each of a batch's), and a refused send none.
        ZEROCOPY = 1;
    }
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

/// What a socket's error queue reports of its sends.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TxReport {
    /// A transmit timestamp (with [`SockOpt::Timestamping`]).
    Stamp(TxStamp),
    /// The zero-copy sends numbered `sends` are done: the kernel holds their pages no more
    /// (`SO_EE_ORIGIN_ZEROCOPY`). Each socket numbers its zero-copy sends from 0, one number per
    /// message the kernel took (a batch numbers each of its messages; a refused send takes
    /// none); the numbers wrap at `u32::MAX`, and one report can straddle the wrap.
    ZeroCopyDone {
        /// The sends' numbers, first to last.
        sends: ZeroCopySends,
        /// The kernel copied the bytes after all (`SO_EE_CODE_ZEROCOPY_COPIED`): on loopback,
        /// and on a card that cannot send from the pages, so zero-copy saves nothing there.
        copied: bool,
    },
}

/// The numbers of the zero-copy sends one report says are done: `first` to `last`, counted
/// modulo 2^32, so `last` is below `first` in a report that straddles the wrap.
///
/// ```
/// use worldports::ZeroCopySends;
///
/// let wrapped = ZeroCopySends { first: u32::MAX - 1, last: 1 };
/// assert!(wrapped.covers(u32::MAX) && wrapped.covers(0) && !wrapped.covers(2));
/// assert_eq!(wrapped.count(), 4);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZeroCopySends {
    /// The first send's number.
    pub first: u32,
    /// The last send's number.
    pub last: u32,
}

impl ZeroCopySends {
    /// Returns whether send `n` is one of these.
    #[must_use]
    pub const fn covers(&self, n: u32) -> bool {
        n.wrapping_sub(self.first) <= self.last.wrapping_sub(self.first)
    }

    /// Returns how many sends these are.
    #[must_use]
    pub const fn count(&self) -> u64 {
        self.last.wrapping_sub(self.first) as u64 + 1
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
    /// How long a receive with nothing queued polls the card's receive queue itself, in place
    /// of sleeping until the card's interrupt (`SO_BUSY_POLL`, in microseconds). Any process
    /// may set it.
    BusyPoll(Duration),
    /// Prefer busy polling to the card's interrupts: while the program keeps polling, the
    /// kernel leaves the queue's interrupt off (`SO_PREFER_BUSY_POLL`). Turning it on needs
    /// `CAP_NET_ADMIN`, and is `EPERM` without it; turning it off needs nothing.
    PreferBusyPoll(bool),
    /// The most packets one busy poll takes from the queue (`SO_BUSY_POLL_BUDGET`). Raising it
    /// above the socket's present budget, which starts at 0 (the kernel's own default of 8
    /// packets), needs `CAP_NET_ADMIN`, and is `EPERM` without it. The kernel has no read of it.
    BusyPollBudget(u16),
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
    /// Let sends with [`SendFlags::ZEROCOPY`] go without a copy (`SO_ZEROCOPY`).
    ZeroCopy(bool),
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

/// The process and the user at the other end of a Unix socket, as the kernel recorded them when
/// the connection was made ([`Net::peer_credentials`](crate::Net::peer_credentials)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PeerCredentials {
    /// Its process ID, in the caller's PID namespace: `None` for a process that namespace cannot
    /// see, one outside the caller's container.
    pub pid: Option<Pid>,
    /// Its effective user ID, as the caller's user namespace maps it.
    pub uid: u32,
    /// Its effective group ID, mapped the same way.
    pub gid: u32,
}

impl PeerCredentials {
    /// Returns the credentials of process `pid`, run by user `uid` and group `gid`.
    #[must_use]
    pub const fn new(pid: Option<Pid>, uid: u32, gid: u32) -> Self {
        Self { pid, uid, gid }
    }
}

/// Counts a `Net` keeps for the whole process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NetStats {
    /// Name lookups abandoned at their deadline that the C library still runs. Each is freed
    /// once it ends; one that never ends (a kernel that did not start it) is counted for good.
    pub resolve_leaks: u64,
}

/// A netlink request the kernel refused with words of its own.
///
/// The words are the extended acknowledgement's `NLMSGERR_ATTR_MSG`; the refusal sits inside an
/// `io::Error` of the kind its `errno` reads as. The `errno` is kept here, as
/// [`errno_of`](crate::errno_of) reads it; [`std::io::Error::raw_os_error`] answers `None` for
/// such an error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message} (os error {errno})")]
#[non_exhaustive]
pub struct NetlinkRefusal {
    /// The kernel's `errno`.
    pub errno: i32,
    /// The kernel's words: what in the request it refused.
    pub message: String,
}

impl NetlinkRefusal {
    /// Returns the refusal of `errno`, with the kernel's words `message`.
    #[must_use]
    pub const fn new(errno: i32, message: String) -> Self {
        Self { errno, message }
    }
}
