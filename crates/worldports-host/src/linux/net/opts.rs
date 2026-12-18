//! `setsockopt(2)` of one typed option: its level, name and value, by the socket's family where
//! IPv4 and IPv6 name it differently.

use core::{ffi::c_int, time::Duration};
use std::{
    io,
    net::IpAddr,
    os::fd::{AsRawFd, BorrowedFd},
};

use super::{super::os::check, getsockopt};
use worldports::{MtuDiscover, SockOpt};

/// `SO_DOMAIN` (asm-generic, as on x86-64 and AArch64).
pub(crate) const SO_DOMAIN: c_int = 39;
/// `SO_BUSY_POLL`.
const SO_BUSY_POLL: c_int = 46;
/// `SO_PREFER_BUSY_POLL` (Linux 5.11).
const SO_PREFER_BUSY_POLL: c_int = 69;
/// `SO_BUSY_POLL_BUDGET` (Linux 5.11).
const SO_BUSY_POLL_BUDGET: c_int = 70;
/// `SO_ZEROCOPY` (Linux 4.14).
const SO_ZEROCOPY: c_int = 60;
/// `SO_TIMESTAMPING` (`SO_TIMESTAMPING_OLD`, whose times are already 64-bit on 64-bit targets).
const SO_TIMESTAMPING: c_int = 37;

/// Sets `opt` on `fd`; an option IPv4 and IPv6 name differently reads the socket's family first
/// (`SO_DOMAIN`), and `KeepAlive(Some(idle))` is two calls, `SO_KEEPALIVE` then `TCP_KEEPIDLE`.
pub(crate) fn setsockopt(fd: BorrowedFd<'_>, opt: SockOpt) -> io::Result<()> {
    let int = |b: bool| c_int::from(b);
    match opt {
        SockOpt::NoDelay(on) => set(fd, libc::IPPROTO_TCP, libc::TCP_NODELAY, &int(on)),
        SockOpt::ReuseAddr(on) => set(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, &int(on)),
        SockOpt::ReusePort(on) => set(fd, libc::SOL_SOCKET, libc::SO_REUSEPORT, &int(on)),
        SockOpt::Broadcast(on) => set(fd, libc::SOL_SOCKET, libc::SO_BROADCAST, &int(on)),
        SockOpt::RecvBuffer(n) => set(fd, libc::SOL_SOCKET, libc::SO_RCVBUF, &saturating(n)),
        SockOpt::SendBuffer(n) => set(fd, libc::SOL_SOCKET, libc::SO_SNDBUF, &saturating(n)),
        SockOpt::KeepAlive(None) => set(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, &0),
        SockOpt::KeepAlive(Some(idle)) => {
            set(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, &1)?;
            set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, &secs(idle))
        }
        SockOpt::KeepAliveInterval(d) => set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, &secs(d)),
        SockOpt::KeepAliveCount(n) => set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPCNT, &saturating(n)),
        SockOpt::TcpUserTimeout(d) => set(fd, libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, &u32::try_from(d.as_millis()).unwrap_or(u32::MAX)),
        SockOpt::BusyPoll(d) => set(fd, libc::SOL_SOCKET, SO_BUSY_POLL, &c_int::try_from(d.as_micros()).unwrap_or(c_int::MAX)),
        SockOpt::PreferBusyPoll(on) => set(fd, libc::SOL_SOCKET, SO_PREFER_BUSY_POLL, &int(on)),
        SockOpt::BusyPollBudget(packets) => set(fd, libc::SOL_SOCKET, SO_BUSY_POLL_BUDGET, &c_int::from(packets)),
        SockOpt::Timestamping(flags) => set(fd, libc::SOL_SOCKET, SO_TIMESTAMPING, &flags.bits()),
        SockOpt::Tos(tos) => by_family(fd, (libc::IP_TOS, libc::IPV6_TCLASS), &c_int::from(tos)),
        SockOpt::RecvTos(on) => by_family(fd, (libc::IP_RECVTOS, libc::IPV6_RECVTCLASS), &int(on)),
        SockOpt::PktInfo(on) => by_family(fd, (libc::IP_PKTINFO, libc::IPV6_RECVPKTINFO), &int(on)),
        SockOpt::Ttl(n) => by_family(fd, (libc::IP_TTL, libc::IPV6_UNICAST_HOPS), &saturating(n)),
        SockOpt::MtuDiscover(m) => {
            let v = match m {
                MtuDiscover::Do => libc::IP_PMTUDISC_DO,
                MtuDiscover::Dont => libc::IP_PMTUDISC_DONT,
                MtuDiscover::Probe => libc::IP_PMTUDISC_PROBE,
            };
            by_family(fd, (libc::IP_MTU_DISCOVER, libc::IPV6_MTU_DISCOVER), &v)
        }
        SockOpt::MulticastJoin { group, interface } => membership(fd, group, interface, true),
        SockOpt::MulticastLeave { group, interface } => membership(fd, group, interface, false),
        SockOpt::MulticastLoop(on) => by_family(fd, (libc::IP_MULTICAST_LOOP, libc::IPV6_MULTICAST_LOOP), &int(on)),
        SockOpt::MulticastTtl(n) => by_family(fd, (libc::IP_MULTICAST_TTL, libc::IPV6_MULTICAST_HOPS), &saturating(n)),
        SockOpt::UdpSegment(n) => set(fd, libc::SOL_UDP, libc::UDP_SEGMENT, &c_int::from(n)),
        SockOpt::UdpGro(on) => set(fd, libc::SOL_UDP, libc::UDP_GRO, &int(on)),
        SockOpt::ZeroCopy(on) => set(fd, libc::SOL_SOCKET, SO_ZEROCOPY, &int(on)),
        _ => Err(io::Error::from_raw_os_error(libc::ENOPROTOOPT)),
    }
}

/// `n` as a `c_int`, the kernel's most past it.
fn saturating(n: impl TryInto<c_int>) -> c_int {
    n.try_into().unwrap_or(c_int::MAX)
}

/// `d` in whole seconds, at least one: the keepalive options count seconds from 1.
fn secs(d: Duration) -> c_int {
    saturating(d.as_secs().max(1))
}

/// `setsockopt(2)` of `value` as option `name` at `level`.
fn set<T>(fd: BorrowedFd<'_>, level: c_int, name: c_int, value: &T) -> io::Result<()> {
    let len = libc::socklen_t::try_from(size_of::<T>()).expect("invariant: an option's value is a few bytes");
    // SAFETY: `value` is a live `T` of `len` bytes, which the kernel only reads.
    check(unsafe { libc::setsockopt(fd.as_raw_fd(), level, name, (&raw const *value).cast(), len) }).map(drop)
}

/// The socket's family: `AF_INET6` or anything else, read as `SO_DOMAIN`.
pub(super) fn is_v6(fd: BorrowedFd<'_>) -> io::Result<bool> {
    let mut v = [0u8; size_of::<c_int>()];
    getsockopt(fd, libc::SOL_SOCKET, SO_DOMAIN, &mut v)?;
    Ok(c_int::from_ne_bytes(v) == libc::AF_INET6)
}

/// Sets the IPv4 option `v4` or the IPv6 option `v6`, by the socket's family.
fn by_family<T>(fd: BorrowedFd<'_>, (v4, v6): (c_int, c_int), value: &T) -> io::Result<()> {
    if is_v6(fd)? {
        set(fd, libc::IPPROTO_IPV6, v6, value)
    } else {
        set(fd, libc::IPPROTO_IP, v4, value)
    }
}

/// Joins (`join`) or leaves multicast `group` on interface index `interface`, by the group's
/// family.
fn membership(fd: BorrowedFd<'_>, group: IpAddr, interface: u32, join: bool) -> io::Result<()> {
    match group {
        IpAddr::V4(g) => {
            let req = libc::ip_mreqn {
                imr_multiaddr: libc::in_addr {
                    s_addr: u32::from_ne_bytes(g.octets()),
                },
                imr_address: libc::in_addr { s_addr: 0 },
                imr_ifindex: saturating(interface),
            };
            set(fd, libc::IPPROTO_IP, if join { libc::IP_ADD_MEMBERSHIP } else { libc::IP_DROP_MEMBERSHIP }, &req)
        }
        IpAddr::V6(g) => {
            let req = libc::ipv6_mreq {
                ipv6mr_multiaddr: libc::in6_addr { s6_addr: g.octets() },
                ipv6mr_interface: interface,
            };
            set(fd, libc::IPPROTO_IPV6, if join { libc::IPV6_ADD_MEMBERSHIP } else { libc::IPV6_DROP_MEMBERSHIP }, &req)
        }
    }
}
