//! `Kernel`'s rows for sockets: each socket non-blocking and close-on-exec, each byte call
//! `MSG_DONTWAIT`, each send `MSG_NOSIGNAL`.

/// Expands to `Kernel`'s rows for sockets.
macro_rules! net_rows {
    () => {
        /// `socket(2)` of `domain` and `kind`, non-blocking and close-on-exec.
        #[inline]
        #[track_caller]
        fn socket(&self, domain: SocketDomain, kind: SocketKind) -> io::Result<OwnedFd> {
            admit!(self, Socket);
            raw_net::socket(domain, kind)
        }
        /// `socketpair(2)` `AF_UNIX` of `kind`, non-blocking and close-on-exec.
        #[inline]
        #[track_caller]
        fn socketpair(&self, kind: SocketKind) -> io::Result<(OwnedFd, OwnedFd)> {
            admit!(self, Socketpair);
            raw_net::socketpair(kind)
        }
        /// `bind(2)` of `fd` to `addr`.
        #[inline]
        #[track_caller]
        fn bind(&self, fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
            admit!(self, Bind);
            raw_net::bind(fd, addr)
        }
        /// `listen(2)` on `fd`.
        #[inline]
        #[track_caller]
        fn listen(&self, fd: BorrowedFd<'_>, backlog: u32) -> io::Result<()> {
            admit!(self, Listen);
            raw_net::listen(fd, backlog)
        }
        /// `accept4(2)` on `fd`, non-blocking and close-on-exec: the connection and its peer.
        #[inline]
        #[track_caller]
        fn accept4(&self, fd: BorrowedFd<'_>) -> io::Result<(OwnedFd, NetAddr)> {
            admit!(self, Accept4);
            raw_net::accept4(fd)
        }
        /// `connect(2)` of `fd` to `addr`; a connect still under way is `EINPROGRESS`.
        #[inline]
        #[track_caller]
        fn connect(&self, fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
            admit!(self, Connect);
            raw_net::connect(fd, addr)
        }
        /// `sendto(2)` of `buf` to `to`, or the connected peer: the count sent.
        #[inline]
        #[track_caller]
        fn sendto(&self, fd: BorrowedFd<'_>, buf: &[u8], to: Option<SocketAddr>) -> io::Result<usize> {
            admit!(self, Sendto);
            raw_net::sendto(fd, buf, to)
        }
        /// `recvfrom(2)` into `buf`: the count received and the sender.
        #[inline]
        #[track_caller]
        fn recvfrom(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<(usize, NetAddr)> {
            admit!(self, Recvfrom);
            raw_net::recvfrom(fd, buf)
        }
        /// `sendmsg(2)` of `bytes` with `fds` as `SCM_RIGHTS`: the bytes sent.
        #[inline]
        #[track_caller]
        fn send_fds(&self, socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
            admit!(self, SendFds);
            raw_net::send_fds(socket, fds, bytes)
        }
        /// `recvmsg(2)` into `buf`, taking up to `max_fds` descriptors, close-on-exec: the bytes
        /// read and the descriptors.
        #[inline]
        #[track_caller]
        fn recv_fds(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
            admit!(self, RecvFds);
            raw_net::recv_fds(socket, buf, max_fds)
        }
        /// `getsockname(2)` of `fd`.
        #[inline]
        #[track_caller]
        fn getsockname(&self, fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
            admit!(self, Getsockname);
            raw_net::getsockname(fd)
        }
        /// `getpeername(2)` of `fd`.
        #[inline]
        #[track_caller]
        fn getpeername(&self, fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
            admit!(self, Getpeername);
            raw_net::getpeername(fd)
        }
        /// `shutdown(2)` of `fd`.
        #[inline]
        #[track_caller]
        fn shutdown(&self, fd: BorrowedFd<'_>, how: Shutdown) -> io::Result<()> {
            admit!(self, Shutdown);
            raw_net::shutdown(fd, how)
        }
        /// `setsockopt(2)` of `opt`: for an option IPv4 and IPv6 name differently, after reading
        /// the socket's family (`SO_DOMAIN`); `KeepAlive(Some(idle))` sets `SO_KEEPALIVE` and
        /// `TCP_KEEPIDLE`.
        #[inline]
        #[track_caller]
        fn setsockopt(&self, fd: BorrowedFd<'_>, opt: SockOpt) -> io::Result<()> {
            admit!(self, Setsockopt);
            raw_net::setsockopt(fd, opt)
        }
        /// `getsockopt(2)` of option `name` at `level` into `value`: the length written.
        #[inline]
        #[track_caller]
        fn getsockopt(&self, fd: BorrowedFd<'_>, level: c_int, name: c_int, value: &mut [u8]) -> io::Result<usize> {
            admit!(self, Getsockopt);
            raw_net::getsockopt(fd, level, name, value)
        }
    };
}

pub(super) use net_rows;
