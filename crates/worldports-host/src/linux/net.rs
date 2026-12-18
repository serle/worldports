//! The socket calls `LibcNet` makes, one function each: every socket non-blocking and
//! close-on-exec, every byte call `MSG_DONTWAIT`, every send `MSG_NOSIGNAL`.

mod caps;
mod dcb;
mod devlink;
mod devmem;
mod ethtool;
mod fds;
mod link;
mod msg;
mod netdev;
mod netlink;
mod opts;
mod phc;
mod rdma;
mod resolve;
mod xdp;

use core::{ffi::c_int, mem, ptr};
use std::{
    ffi::OsStr,
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    os::{
        fd::{AsRawFd, BorrowedFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::PathBuf,
    vec::Vec,
};

pub(crate) use self::caps::{ethtool_features, ethtool_rings, xdp_features};
pub(crate) use self::dcb::dcb_get;
pub(crate) use self::devlink::{devlink_eswitch_mode, devlink_info, devlink_ports};
pub(crate) use self::devmem::{devmem_dontneed, recv_devmem, send_devmem};
pub(crate) use self::ethtool::{channels as ethtool_channels, drvinfo as ethtool_drvinfo, ring_sizes as ethtool_ring_sizes, ts_info as ethtool_ts_info};
pub(crate) use self::fds::{recv_fds, recv_fds_into, send_fds};
pub(crate) use self::link::{getifaddrs, if_nametoindex, rtnl_getlink};
pub(crate) use self::msg::{MsgRoom, recv_errqueue, recvmmsg, recvmsg, sendmmsg, sendmsg};
pub(crate) use self::netdev::{devmem_bind_rx, devmem_bind_tx, netdev_queue_get, netdev_queues};
pub(crate) use self::opts::{SO_DOMAIN, setsockopt};
pub(crate) use self::phc::{phc_gettime, phc_offset, phc_open};
pub(crate) use self::rdma::{rdma_dev_get, rdma_sys_get};
pub use self::resolve::NameLookup;
pub(crate) use self::resolve::{free, leaks as resolve_leaks, let_go, may_start};
pub use self::xdp::XdpRing;
pub(crate) use self::xdp::{xdp_bind, xdp_ring_size, xdp_socket, xdp_umem_reg};
use super::os::{check, owned};
use worldports::{NetAddr, Shutdown, SocketDomain, SocketKind};

/// The byte offset of `sun_path` in a `sockaddr_un`: the length of an unnamed Unix address.
const SUN_PATH: usize = mem::offset_of!(libc::sockaddr_un, sun_path);

/// A C value the kernel reads and writes: plain integers, valid for any bytes.
///
/// # Safety
/// The implementor is `repr(C)` (or an integer), and every byte pattern of its size is a valid
/// value.
unsafe trait Plain: Copy {}

/// Marks libc's structs of integers and integer arrays as [`Plain`].
macro_rules! plain {
    ($($ty:ty),*) => {$(
        // SAFETY: an integer, or libc's `repr(C)` struct of integers and integer arrays.
        unsafe impl Plain for $ty {}
    )*};
}

plain!(
    u8,
    u16,
    c_int,
    libc::sockaddr_in,
    libc::sockaddr_in6,
    libc::sockaddr_un,
    libc::cmsghdr,
    libc::in_pktinfo,
    libc::in6_pktinfo,
    libc::timespec,
    libc::sock_extended_err
);

/// A socket address as the kernel reads and writes it: a `sockaddr_storage` and the length used.
pub(crate) struct RawAddr {
    storage: libc::sockaddr_storage,
    len: libc::socklen_t,
}

impl RawAddr {
    /// Room for any address, for a call to fill.
    fn room() -> Self {
        // SAFETY: an all-zero `sockaddr_storage` is valid: plain integers.
        let storage = unsafe { mem::zeroed() };
        Self {
            storage,
            len: socklen(size_of::<libc::sockaddr_storage>()),
        }
    }

    /// Copies the address `v` (a `sockaddr_*`) into the storage, `len` bytes of it used.
    fn put<T: Plain>(&mut self, v: &T, len: usize) {
        const { assert!(size_of::<T>() <= size_of::<libc::sockaddr_storage>()) };
        // SAFETY: `v` is a live `T`, and the storage has room for one (asserted above); the two
        // do not overlap.
        unsafe { ptr::copy_nonoverlapping(ptr::from_ref(v).cast::<u8>(), (&raw mut self.storage).cast::<u8>(), size_of::<T>()) };
        self.len = socklen(len);
    }

    /// Reads the storage as the address `T` (a `sockaddr_*`) the kernel wrote.
    fn get<T: Plain>(&self) -> T {
        const { assert!(size_of::<T>() <= size_of::<libc::sockaddr_storage>() && align_of::<T>() <= align_of::<libc::sockaddr_storage>()) };
        // SAFETY: the storage is larger than and aligned for `T` (asserted above), and a
        // `Plain` value is valid for any bytes.
        unsafe { (&raw const self.storage).cast::<T>().read() }
    }

    /// The address in `bytes`, as a resolver answered it: at most a `sockaddr_storage`.
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut raw = Self::room();
        let n = bytes.len().min(size_of::<libc::sockaddr_storage>());
        // SAFETY: `n` bytes fit the storage and are readable from `bytes`; the two do not overlap.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), (&raw mut raw.storage).cast::<u8>(), n) };
        raw.len = socklen(n);
        raw
    }

    /// The address `addr`, encoded: `ENAMETOOLONG` for a Unix path past `sun_path`.
    fn of(addr: &NetAddr) -> io::Result<Self> {
        let mut raw = Self::room();
        match addr {
            NetAddr::Ip(SocketAddr::V4(a)) => {
                let sin = libc::sockaddr_in {
                    sin_family: family(libc::AF_INET),
                    sin_port: a.port().to_be(),
                    sin_addr: libc::in_addr {
                        s_addr: u32::from_ne_bytes(a.ip().octets()),
                    },
                    sin_zero: [0; 8],
                };
                raw.put(&sin, size_of::<libc::sockaddr_in>());
            }
            NetAddr::Ip(SocketAddr::V6(a)) => {
                let sin6 = libc::sockaddr_in6 {
                    sin6_family: family(libc::AF_INET6),
                    sin6_port: a.port().to_be(),
                    sin6_flowinfo: a.flowinfo(),
                    sin6_addr: libc::in6_addr { s6_addr: a.ip().octets() },
                    sin6_scope_id: a.scope_id(),
                };
                raw.put(&sin6, size_of::<libc::sockaddr_in6>());
            }
            NetAddr::Unix(path) => {
                let (sun, len) = unix(path.as_os_str().as_bytes(), false)?;
                raw.put(&sun, len);
            }
            NetAddr::UnixAbstract(name) => {
                let (sun, len) = unix(name, true)?;
                raw.put(&sun, len);
            }
            NetAddr::Unnamed => {
                let (sun, _) = unix(&[], false)?;
                raw.put(&sun, SUN_PATH);
            }
        }
        Ok(raw)
    }

    /// The address the kernel wrote: an address of a family other than IP and Unix is
    /// [`NetAddr::Unnamed`].
    fn to_addr(&self) -> NetAddr {
        let len = usize::try_from(self.len).unwrap_or(0).min(size_of::<libc::sockaddr_storage>());
        match c_int::from(self.storage.ss_family) {
            libc::AF_INET if len >= size_of::<libc::sockaddr_in>() => {
                let sin: libc::sockaddr_in = self.get();
                NetAddr::Ip(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes()), u16::from_be(sin.sin_port))))
            }
            libc::AF_INET6 if len >= size_of::<libc::sockaddr_in6>() => {
                let sin6: libc::sockaddr_in6 = self.get();
                NetAddr::Ip(SocketAddr::V6(SocketAddrV6::new(
                    Ipv6Addr::from(sin6.sin6_addr.s6_addr),
                    u16::from_be(sin6.sin6_port),
                    sin6.sin6_flowinfo,
                    sin6.sin6_scope_id,
                )))
            }
            libc::AF_UNIX if len > SUN_PATH => {
                let sun: libc::sockaddr_un = self.get();
                let bytes: Vec<u8> = sun.sun_path[..(len - SUN_PATH).min(sun.sun_path.len())].iter().map(|c| c.to_ne_bytes()[0]).collect();
                match bytes.split_first() {
                    Some((0, name)) => NetAddr::UnixAbstract(name.to_vec()),
                    _ => {
                        let path = bytes.split(|b| *b == 0).next().unwrap_or_default();
                        NetAddr::Unix(PathBuf::from(OsStr::from_bytes(path)))
                    }
                }
            }
            _ => NetAddr::Unnamed,
        }
    }

    pub(crate) fn as_ptr(&self) -> *const libc::sockaddr {
        (&raw const self.storage).cast()
    }

    /// The IP address `addr`, encoded.
    pub(crate) fn ip(addr: SocketAddr) -> Self {
        Self::of(&NetAddr::Ip(addr)).unwrap_or_else(|_| unreachable!("an IP address always encodes"))
    }

    /// The bytes of the storage the address uses.
    pub(crate) const fn len(&self) -> libc::socklen_t {
        self.len
    }
}

/// A Unix address of `bytes` and its length: a path, or with `hidden` a name in the abstract
/// namespace (after a NUL). A path with a NUL byte is refused: the kernel would read it as the
/// path before the NUL.
fn unix(bytes: &[u8], hidden: bool) -> io::Result<(libc::sockaddr_un, usize)> {
    // SAFETY: an all-zero `sockaddr_un` is valid: plain integers.
    let mut sun: libc::sockaddr_un = unsafe { mem::zeroed() };
    let start = usize::from(hidden);
    // A path keeps a NUL after it; an abstract name has one before it.
    if start + bytes.len() + usize::from(!hidden) > sun.sun_path.len() {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    if !hidden && bytes.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a Unix socket path with a NUL byte"));
    }
    sun.sun_family = family(libc::AF_UNIX);
    for (d, s) in sun.sun_path[start..].iter_mut().zip(bytes) {
        *d = libc::c_char::from_ne_bytes([*s]);
    }
    let len = SUN_PATH + start + bytes.len() + usize::from(!hidden);
    Ok((sun, len))
}

/// `af` as the `sa_family_t` an address carries.
fn family(af: c_int) -> libc::sa_family_t {
    libc::sa_family_t::try_from(af).expect("invariant: an address family fits `sa_family_t`")
}

/// `len` as a `socklen_t`: every length here is at most a `sockaddr_storage`.
fn socklen(len: usize) -> libc::socklen_t {
    libc::socklen_t::try_from(len).expect("invariant: an address length fits `socklen_t`")
}

/// `n` from a call that answers a count or `-1`.
fn count(n: isize) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// The kernel's number for `domain`.
pub(crate) const fn domain_of(domain: SocketDomain) -> c_int {
    match domain {
        SocketDomain::Inet => libc::AF_INET,
        SocketDomain::Inet6 => libc::AF_INET6,
        SocketDomain::Unix => libc::AF_UNIX,
        SocketDomain::Other(n) => n,
    }
}

/// The kernel's type for `kind`.
const fn kind_of(kind: SocketKind) -> c_int {
    match kind {
        SocketKind::Stream => libc::SOCK_STREAM,
        SocketKind::Datagram => libc::SOCK_DGRAM,
        SocketKind::Seqpacket => libc::SOCK_SEQPACKET,
    }
}

/// `socket(2)` of `domain` and `kind`, non-blocking and close-on-exec.
pub(crate) fn socket(domain: SocketDomain, kind: SocketKind) -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::socket(domain_of(domain), kind_of(kind) | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}

/// `socketpair(2)` `AF_UNIX` of `kind`, non-blocking and close-on-exec.
pub(crate) fn socketpair(kind: SocketKind) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as c_int; 2];
    // SAFETY: `fds` holds two writable descriptors.
    check(unsafe { libc::socketpair(libc::AF_UNIX, kind_of(kind) | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) })?;
    // SAFETY: `socketpair` succeeded, so `fds[0]` is a new descriptor nobody else owns.
    let a = unsafe { owned(fds[0])? };
    // SAFETY: as `fds[0]`.
    let b = unsafe { owned(fds[1])? };
    Ok((a, b))
}

/// `bind(2)` of `fd` to `addr`.
pub(crate) fn bind(fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
    let raw = RawAddr::of(addr)?;
    // SAFETY: `raw` is a live address of `raw.len` bytes.
    check(unsafe { libc::bind(fd.as_raw_fd(), raw.as_ptr(), raw.len) }).map(drop)
}

/// `listen(2)` on `fd`, a backlog past `c_int` taken as the kernel's most.
pub(crate) fn listen(fd: BorrowedFd<'_>, backlog: u32) -> io::Result<()> {
    // SAFETY: no pointer argument.
    check(unsafe { libc::listen(fd.as_raw_fd(), c_int::try_from(backlog).unwrap_or(c_int::MAX)) }).map(drop)
}

/// `connect(2)` of `fd` to `addr`: `EINPROGRESS` and `EAGAIN` are the caller's to read.
pub(crate) fn connect(fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
    let raw = RawAddr::of(addr)?;
    // SAFETY: `raw` is a live address of `raw.len` bytes.
    check(unsafe { libc::connect(fd.as_raw_fd(), raw.as_ptr(), raw.len) }).map(drop)
}

/// `accept4(2)` on `fd`, non-blocking and close-on-exec: the connection and its peer.
pub(crate) fn accept4(fd: BorrowedFd<'_>) -> io::Result<(OwnedFd, NetAddr)> {
    let mut raw = RawAddr::room();
    // SAFETY: `raw` is writable room of `raw.len` bytes, and `raw.len` is writable.
    let s = unsafe { libc::accept4(fd.as_raw_fd(), (&raw mut raw.storage).cast(), &raw mut raw.len, libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC) };
    // SAFETY: `s` is the call's result: -1, or a new descriptor nobody else owns.
    let s = unsafe { owned(s)? };
    Ok((s, raw.to_addr()))
}

/// `sendto(2)` of `buf` on `fd`, to `to` or the connected peer.
pub(crate) fn sendto(fd: BorrowedFd<'_>, buf: &[u8], to: Option<SocketAddr>) -> io::Result<usize> {
    let flags = libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL;
    let n = match to {
        Some(to) => {
            let raw = RawAddr::of(&NetAddr::Ip(to))?;
            // SAFETY: `buf` is readable for its length, and `raw` is a live address.
            unsafe { libc::sendto(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len(), flags, raw.as_ptr(), raw.len) }
        }
        // SAFETY: `buf` is readable for its length; no address.
        None => unsafe { libc::sendto(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len(), flags, ptr::null(), 0) },
    };
    count(n)
}

/// `recvfrom(2)` into `buf` on `fd`: the count and the sender.
pub(crate) fn recvfrom(fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<(usize, NetAddr)> {
    let mut raw = RawAddr::room();
    // SAFETY: `buf` is writable for its length; `raw` is writable room of `raw.len` bytes.
    let n = unsafe { libc::recvfrom(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT, (&raw mut raw.storage).cast(), &raw mut raw.len) };
    Ok((count(n)?, raw.to_addr()))
}

/// `getsockname(2)` of `fd`.
pub(crate) fn getsockname(fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
    let mut raw = RawAddr::room();
    // SAFETY: `raw` is writable room of `raw.len` bytes.
    check(unsafe { libc::getsockname(fd.as_raw_fd(), (&raw mut raw.storage).cast(), &raw mut raw.len) })?;
    Ok(raw.to_addr())
}

/// `getpeername(2)` of `fd`.
pub(crate) fn getpeername(fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
    let mut raw = RawAddr::room();
    // SAFETY: `raw` is writable room of `raw.len` bytes.
    check(unsafe { libc::getpeername(fd.as_raw_fd(), (&raw mut raw.storage).cast(), &raw mut raw.len) })?;
    Ok(raw.to_addr())
}

/// `shutdown(2)` of `fd`.
pub(crate) fn shutdown(fd: BorrowedFd<'_>, how: Shutdown) -> io::Result<()> {
    let how = match how {
        Shutdown::Read => libc::SHUT_RD,
        Shutdown::Write => libc::SHUT_WR,
        Shutdown::Both => libc::SHUT_RDWR,
    };
    // SAFETY: no pointer argument.
    check(unsafe { libc::shutdown(fd.as_raw_fd(), how) }).map(drop)
}

/// `getsockopt(2)` of option `name` at `level` into `value`: the length the kernel wrote.
pub(crate) fn getsockopt(fd: BorrowedFd<'_>, level: c_int, name: c_int, value: &mut [u8]) -> io::Result<usize> {
    let mut len = libc::socklen_t::try_from(value.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: `value` is writable for `len` bytes, and `len` is writable.
    check(unsafe { libc::getsockopt(fd.as_raw_fd(), level, name, value.as_mut_ptr().cast(), &raw mut len) })?;
    Ok(usize::try_from(len).unwrap_or(usize::MAX))
}

#[cfg(test)]
mod tests {
    use std::{net::SocketAddr, path::PathBuf};

    use super::RawAddr;
    use worldports::NetAddr;

    /// Every address round-trips through the kernel's encoding.
    #[test]
    fn an_address_reads_back_as_written() {
        let v6: SocketAddr = "[fe80::1%3]:5912".parse().expect("an address");
        for addr in [
            NetAddr::Ip("127.0.0.1:5912".parse().expect("an address")),
            NetAddr::Ip(v6),
            NetAddr::Unix(PathBuf::from("/run/spx/quotes.sock")),
            NetAddr::UnixAbstract(b"spx-quotes".to_vec()),
            NetAddr::Unnamed,
        ] {
            assert_eq!(RawAddr::of(&addr).expect("encodes").to_addr(), addr);
        }
    }

    /// A Unix path with no room for its NUL is refused before any call.
    #[test]
    fn a_path_past_sun_path_is_too_long() {
        let long = NetAddr::Unix(PathBuf::from("x".repeat(108)));
        assert_eq!(RawAddr::of(&long).err().and_then(|e| e.raw_os_error()), Some(libc::ENAMETOOLONG));
        let fits = NetAddr::Unix(PathBuf::from("x".repeat(107)));
        assert_eq!(RawAddr::of(&fits).expect("fits").to_addr(), fits);
        let hidden = NetAddr::UnixAbstract(vec![b'y'; 107]);
        assert_eq!(RawAddr::of(&hidden).expect("fits").to_addr(), hidden);
    }
}
