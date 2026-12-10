//! The interface reads: `getifaddrs(3)`, `if_nametoindex(3)`, and `RTM_GETLINK` with the link's
//! speed.

use core::{ffi::CStr, mem::offset_of, ptr, slice};
use std::{
    ffi::CString,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    vec::Vec,
};

use super::{
    ethtool,
    netlink::{self, Scope, attr, text_of, u8_of, u32_of},
};
use worldports::{Interface, InterfaceAddr, Link, OperState};

/// `RTM_GETLINK`.
const RTM_GETLINK: u16 = 18;
/// The bytes of link address glibc's `getifaddrs` keeps (its `sockaddr_ll_max`).
const SLL_ADDR_MAX: usize = 24;
/// `IFLA_ADDRESS`.
const IFLA_ADDRESS: u16 = 1;
/// `IFLA_IFNAME`.
const IFLA_IFNAME: u16 = 3;
/// `IFLA_MTU`.
const IFLA_MTU: u16 = 4;
/// `IFLA_TXQLEN`.
const IFLA_TXQLEN: u16 = 13;
/// `IFLA_OPERSTATE`.
const IFLA_OPERSTATE: u16 = 16;
/// `IFLA_LINKINFO`.
const IFLA_LINKINFO: u16 = 18;
/// `IFLA_INFO_KIND`, within `IFLA_LINKINFO`.
const IFLA_INFO_KIND: u16 = 1;
/// `IFLA_EXT_MASK`.
const IFLA_EXT_MASK: u16 = 29;
/// `IFLA_NUM_TX_QUEUES`.
const IFLA_NUM_TX_QUEUES: u16 = 31;
/// `IFLA_NUM_RX_QUEUES`.
const IFLA_NUM_RX_QUEUES: u16 = 32;
/// `IFLA_CARRIER`.
const IFLA_CARRIER: u16 = 33;
/// `IFLA_GSO_MAX_SIZE`.
const IFLA_GSO_MAX_SIZE: u16 = 41;
/// `IFLA_PARENT_DEV_NAME`.
const IFLA_PARENT_DEV_NAME: u16 = 56;
/// `IFLA_GRO_MAX_SIZE`.
const IFLA_GRO_MAX_SIZE: u16 = 58;
/// `RTEXT_FILTER_SKIP_STATS`: leave the counters out of the reply.
const RTEXT_FILTER_SKIP_STATS: u32 = 1 << 3;
/// The length of `struct ifinfomsg`.
const IFINFOMSG: usize = 16;

/// Whether `ifname` could name an interface: a name the kernel would refuse names none.
pub(super) fn valid(ifname: &str) -> io::Result<()> {
    if ifname.is_empty() || ifname.len() >= 16 || ifname.contains(['\0', '/']) {
        return Err(io::Error::from_raw_os_error(libc::ENODEV));
    }
    Ok(())
}

/// `getifaddrs(3)`: the interfaces in the order the list first names them.
pub(crate) fn getifaddrs() -> io::Result<Vec<Interface>> {
    let mut list = ptr::null_mut();
    // SAFETY: `list` is writable; on success it holds a list this function frees below.
    if unsafe { libc::getifaddrs(&raw mut list) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut out: Vec<Interface> = Vec::new();
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list `getifaddrs` made, live until `freeifaddrs`.
        let entry = unsafe { &*at };
        at = entry.ifa_next;
        // SAFETY: every entry's name is a NUL-terminated string the list owns.
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned();
        let i = match out.iter().position(|i| i.name == name) {
            Some(i) => i,
            None => {
                out.push(Interface { name, ..Interface::default() });
                out.len() - 1
            }
        };
        let interface = &mut out[i];
        interface.flags = entry.ifa_flags;
        if entry.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: a non-null address is a `sockaddr`, whose family says its kind.
        let family = c_int_of(unsafe { (*entry.ifa_addr).sa_family });
        // SAFETY (each arm): an address of that family is that family's `sockaddr`, and so is its
        // netmask when present; both are read unaligned.
        match family {
            libc::AF_PACKET => {
                // SAFETY: as above.
                let ll = unsafe { ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_ll>()) };
                interface.index = u32::try_from(ll.sll_ifindex).unwrap_or_default();
                let len = usize::from(ll.sll_halen).min(SLL_ADDR_MAX);
                // SAFETY: glibc allocates each link address as its `sockaddr_ll_max`, whose
                // address field, at `sockaddr_ll`'s offset, holds `SLL_ADDR_MAX` bytes (past
                // `sockaddr_ll`'s 8): the offset is within the allocation.
                let at = unsafe { entry.ifa_addr.cast::<u8>().add(offset_of!(libc::sockaddr_ll, sll_addr)) };
                // SAFETY: as above: `len` bytes from `at` are glibc's, live while the list is.
                interface.hw_addr = unsafe { slice::from_raw_parts(at, len) }.to_vec();
            }
            libc::AF_INET => {
                // SAFETY: as above.
                let a = unsafe { ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in>()) };
                let prefix = if entry.ifa_netmask.is_null() {
                    32
                } else {
                    // SAFETY: as above.
                    unsafe { ptr::read_unaligned(entry.ifa_netmask.cast::<libc::sockaddr_in>()) }.sin_addr.s_addr.count_ones()
                };
                interface.addrs.push(InterfaceAddr {
                    addr: IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr))),
                    prefix: u8::try_from(prefix).unwrap_or(32),
                });
            }
            libc::AF_INET6 => {
                // SAFETY: as above.
                let a = unsafe { ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in6>()) };
                let prefix = if entry.ifa_netmask.is_null() {
                    128
                } else {
                    // SAFETY: as above.
                    let mask = unsafe { ptr::read_unaligned(entry.ifa_netmask.cast::<libc::sockaddr_in6>()) };
                    mask.sin6_addr.s6_addr.iter().map(|b| b.count_ones()).sum()
                };
                interface.addrs.push(InterfaceAddr {
                    addr: IpAddr::V6(Ipv6Addr::from(a.sin6_addr.s6_addr)),
                    prefix: u8::try_from(prefix).unwrap_or(128),
                });
            }
            _ => {}
        }
    }
    // SAFETY: `list` is the list `getifaddrs` made, freed once; no reference into it outlives this.
    unsafe { libc::freeifaddrs(list) };
    Ok(out)
}

/// A `sa_family_t` as the `c_int` the `AF_*` constants are.
fn c_int_of(family: libc::sa_family_t) -> libc::c_int {
    libc::c_int::from(family)
}

/// `if_nametoindex(3)`.
pub(crate) fn if_nametoindex(ifname: &str) -> io::Result<u32> {
    valid(ifname)?;
    let name = CString::new(ifname).map_err(|_| io::Error::from_raw_os_error(libc::ENODEV))?;
    // SAFETY: `name` is a NUL-terminated string, live for the call.
    match unsafe { libc::if_nametoindex(name.as_ptr()) } {
        0 => Err(io::Error::last_os_error()),
        index => Ok(index),
    }
}

/// `RTM_GETLINK` for `ifname`, then its speed (`ETHTOOL_GLINKSETTINGS`).
pub(crate) fn rtnl_getlink(ifname: &str) -> io::Result<Link> {
    valid(ifname)?;
    let mut body = vec![0u8; IFINFOMSG];
    netlink::push_str(&mut body, IFLA_IFNAME, ifname);
    netlink::push_attr(&mut body, IFLA_EXT_MASK, &RTEXT_FILTER_SKIP_STATS.to_ne_bytes());
    let mut link = None;
    netlink::request(libc::NETLINK_ROUTE, RTM_GETLINK, Scope::One, &body, |reply| {
        link = Some(parsed(reply)?);
        Ok(())
    })?;
    let mut link = link.ok_or_else(|| io::Error::from_raw_os_error(libc::ENODEV))?;
    link.speed_mbps = ethtool::speed_mbps(ifname)?;
    Ok(link)
}

/// A `RTM_NEWLINK` reply's link.
fn parsed(reply: &[u8]) -> io::Result<Link> {
    let header = reply.get(..IFINFOMSG).ok_or_else(|| io::Error::other("a short RTM_NEWLINK"))?;
    let rest = &reply[IFINFOMSG..];
    let word = |at: usize| u32::from_ne_bytes(header[at..at + 4].try_into().expect("four bytes"));
    let u32_at = |ty| attr(rest, ty).and_then(u32_of).unwrap_or_default();
    Ok(Link {
        index: word(4),
        name: attr(rest, IFLA_IFNAME).map(text_of).unwrap_or_default(),
        flags: word(8),
        mtu: u32_at(IFLA_MTU),
        oper_state: OperState::from_raw(attr(rest, IFLA_OPERSTATE).and_then(u8_of).unwrap_or_default()),
        carrier: attr(rest, IFLA_CARRIER).and_then(u8_of).is_some_and(|c| c != 0),
        hw_addr: attr(rest, IFLA_ADDRESS).map(<[u8]>::to_vec).unwrap_or_default(),
        txqlen: u32_at(IFLA_TXQLEN),
        tx_queues: u32_at(IFLA_NUM_TX_QUEUES),
        rx_queues: u32_at(IFLA_NUM_RX_QUEUES),
        gso_max_size: u32_at(IFLA_GSO_MAX_SIZE),
        gro_max_size: u32_at(IFLA_GRO_MAX_SIZE),
        kind: attr(rest, IFLA_LINKINFO).and_then(|info| attr(info, IFLA_INFO_KIND)).map(text_of),
        parent: attr(rest, IFLA_PARENT_DEV_NAME).map(text_of),
        speed_mbps: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{IFLA_IFNAME, IFLA_MTU, IFLA_OPERSTATE, parsed};
    use crate::linux::net::netlink::{push_attr, push_str};
    use worldports::OperState;

    #[test]
    fn a_reply_reads_as_its_link() {
        let mut reply = vec![0u8; 16];
        reply[4..8].copy_from_slice(&1u32.to_ne_bytes());
        reply[8..12].copy_from_slice(&0x49u32.to_ne_bytes());
        push_str(&mut reply, IFLA_IFNAME, "lo");
        push_attr(&mut reply, IFLA_MTU, &65_536u32.to_ne_bytes());
        push_attr(&mut reply, IFLA_OPERSTATE, &[6]);
        let link = parsed(&reply).expect("a link");
        assert_eq!((link.index, link.name.as_str(), link.flags, link.mtu, link.oper_state), (1, "lo", 0x49, 65_536, OperState::Up));
        assert!(parsed(&reply[..8]).is_err());
    }
}
