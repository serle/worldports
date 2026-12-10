//! The steps `LibcNet`'s typed calls share: making a socket with its options, accepting and
//! connecting, the byte calls, and reading a socket's facts.

use core::{ffi::c_int, time::Duration};
use std::{
    format, io,
    net::SocketAddr,
    os::fd::{AsFd, BorrowedFd},
    path::Path,
};

use super::{LibcNet, nothing_yet};
use crate::{Kernel, LibcFd, linux::net::SO_DOMAIN, os::counted};
use worldports::{Clock, NetAddr, SockInfo, SockOpt, SocketDomain, SocketKind, TcpInfo};

/// `SO_INCOMING_CPU`.
const SO_INCOMING_CPU: c_int = 49;
/// `SO_INCOMING_NAPI_ID`.
const SO_INCOMING_NAPI_ID: c_int = 56;

/// The errors of a `getsockopt` the socket's family does not have: the option is not there.
fn absent(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENOPROTOOPT | libc::EOPNOTSUPP))
}

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// A socket of `domain` and `kind` with `opts` applied, then `then`: closed through the
    /// kernel if any step fails.
    pub(super) fn made(&self, domain: SocketDomain, kind: SocketKind, opts: &[SockOpt], then: impl FnOnce(BorrowedFd<'_>) -> io::Result<()>) -> io::Result<LibcFd<K>> {
        let fd = self.fd(self.kernel().socket(domain, kind)?);
        for opt in opts {
            self.kernel().setsockopt(fd.as_fd(), *opt)?;
        }
        then(fd.as_fd())?;
        Ok(fd)
    }

    /// A socket of `domain` and `kind` listening at `addr`, with `opts` applied before the bind.
    pub(super) fn listening(&self, domain: SocketDomain, kind: SocketKind, addr: &NetAddr, backlog: u32, opts: &[SockOpt]) -> io::Result<LibcFd<K>> {
        self.made(domain, kind, opts, |fd| {
            self.kernel().bind(fd, addr)?;
            self.kernel().listen(fd, backlog)
        })
    }

    /// A queued connection on listener `l` and its peer, or `None` while none is queued.
    pub(super) fn accepted(&self, l: BorrowedFd<'_>) -> io::Result<Option<(LibcFd<K>, NetAddr)>> {
        Ok(nothing_yet(self.kernel().accept4(l))?.map(|(fd, addr)| (self.fd(fd), addr)))
    }

    /// A Unix socket of `kind` connected to `path`, or `None` while the listener's backlog is
    /// full (the kernel's `EAGAIN`), the socket closed.
    pub(super) fn unix_connected(&self, kind: SocketKind, path: &Path, opts: &[SockOpt]) -> io::Result<Option<LibcFd<K>>> {
        let fd = self.made(SocketDomain::Unix, kind, opts, |_| Ok(()))?;
        Ok(nothing_yet(self.kernel().connect(fd.as_fd(), &NetAddr::Unix(path.to_path_buf())))?.map(|()| fd))
    }

    /// `sendto` of `buf` on `fd`, to `to` or the connected peer: the count, or `None` while the
    /// send buffer is full.
    pub(super) fn sent(&self, fd: BorrowedFd<'_>, buf: &[u8], to: Option<SocketAddr>) -> io::Result<Option<usize>> {
        Ok(nothing_yet(self.kernel().sendto(fd, buf, to))?.map(|n| counted("sendto", n, buf.len())))
    }

    /// `recvfrom` into `buf` on `fd`: the count and the sender, or `None` while nothing has
    /// arrived. An empty `buf` is passed to the kernel like any other.
    pub(super) fn received(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<Option<(usize, NetAddr)>> {
        let room = buf.len();
        Ok(nothing_yet(self.kernel().recvfrom(fd, buf))?.map(|(n, from)| (counted("recvfrom", n, room), from)))
    }

    /// An `int` option of `fd`.
    pub(super) fn int_opt(&self, fd: BorrowedFd<'_>, level: c_int, name: c_int) -> io::Result<c_int> {
        let mut v = [0u8; size_of::<c_int>()];
        let n = self.kernel().getsockopt(fd, level, name, &mut v)?;
        counted("getsockopt", n, v.len());
        Ok(c_int::from_ne_bytes(v))
    }

    /// The socket's kind (`SO_TYPE`), or `None` when `fd` is not a socket.
    ///
    /// # Errors
    /// `Unsupported` for a socket of a kind the contract does not name (raw, reliable datagram).
    pub(super) fn kind_of(&self, fd: BorrowedFd<'_>) -> io::Result<Option<SocketKind>> {
        match self.int_opt(fd, libc::SOL_SOCKET, libc::SO_TYPE) {
            Ok(libc::SOCK_STREAM) => Ok(Some(SocketKind::Stream)),
            Ok(libc::SOCK_DGRAM) => Ok(Some(SocketKind::Datagram)),
            Ok(libc::SOCK_SEQPACKET) => Ok(Some(SocketKind::Seqpacket)),
            Ok(other) => Err(io::Error::new(io::ErrorKind::Unsupported, format!("a socket of type {other}, which `SocketKind` does not name"))),
            Err(e) if e.raw_os_error() == Some(libc::ENOTSOCK) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The socket's domain (`SO_DOMAIN`).
    pub(super) fn domain_of(&self, fd: BorrowedFd<'_>) -> io::Result<SocketDomain> {
        Ok(match self.int_opt(fd, libc::SOL_SOCKET, SO_DOMAIN)? {
            libc::AF_INET => SocketDomain::Inet,
            libc::AF_INET6 => SocketDomain::Inet6,
            libc::AF_UNIX => SocketDomain::Unix,
            other => SocketDomain::Other(other),
        })
    }

    /// What the socket reports about itself: `TCP_INFO` for a TCP socket, and the receive queue's
    /// facts where the kernel has them.
    pub(super) fn info_of(&self, fd: BorrowedFd<'_>) -> io::Result<SockInfo> {
        let mut raw = [0u8; size_of::<libc::tcp_info>()];
        let tcp = match self.kernel().getsockopt(fd, libc::IPPROTO_TCP, libc::TCP_INFO, &mut raw) {
            Ok(n) => Some(tcp_info(&raw[..counted("getsockopt", n, raw.len())])),
            Err(e) if absent(&e) => None,
            Err(e) => return Err(e),
        };
        let napi_id = match self.int_opt(fd, libc::SOL_SOCKET, SO_INCOMING_NAPI_ID) {
            Ok(id) => u32::try_from(id).ok().filter(|&id| id != 0),
            Err(e) if absent(&e) => None,
            Err(e) => return Err(e),
        };
        let incoming_cpu = match self.int_opt(fd, libc::SOL_SOCKET, SO_INCOMING_CPU) {
            Ok(cpu) => u32::try_from(cpu).ok(),
            Err(e) if absent(&e) => None,
            Err(e) => return Err(e),
        };
        Ok(SockInfo { tcp, napi_id, incoming_cpu })
    }
}

/// The facts of a `struct tcp_info` the kernel wrote into `raw` (perhaps shorter than this
/// build's struct: a field past its end reads as zero).
fn tcp_info(raw: &[u8]) -> TcpInfo {
    let mut whole = [0u8; size_of::<libc::tcp_info>()];
    whole[..raw.len()].copy_from_slice(raw);
    // SAFETY: `tcp_info` is integers only, so every byte pattern is a valid value, and the read is
    // unaligned from a buffer of exactly its size.
    let t = unsafe { whole.as_ptr().cast::<libc::tcp_info>().read_unaligned() };
    let micros = |us: u32| Duration::from_micros(u64::from(us));
    TcpInfo {
        state: t.tcpi_state,
        rtt: micros(t.tcpi_rtt),
        rtt_var: micros(t.tcpi_rttvar),
        retransmits: t.tcpi_total_retrans,
        unacked: t.tcpi_unacked,
    }
}
