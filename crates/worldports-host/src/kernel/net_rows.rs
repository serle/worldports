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
        /// [`recv_fds`](Self::recv_fds), each descriptor handed to `take` as it is read, so that
        /// nothing is allocated: the bytes read. A cut message hands none over: its error holds
        /// what arrived.
        #[inline]
        #[track_caller]
        fn recv_fds_into(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize, take: impl FnMut(OwnedFd)) -> io::Result<usize> {
            admit!(self, RecvFdsInto);
            raw_net::recv_fds_into(socket, buf, max_fds, take)
        }
        /// `sendmsg(2)` of `msg` with its metadata as control messages: the bytes sent.
        #[inline]
        #[track_caller]
        fn sendmsg(&self, fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<usize> {
            admit!(self, Sendmsg);
            raw_net::sendmsg(fd, msg)
        }
        /// `recvmsg(2)` into `msg.buf`, filling `msg.meta`: the bytes written.
        #[inline]
        #[track_caller]
        fn recvmsg(&self, fd: BorrowedFd<'_>, msg: &mut RecvMsg<'_>) -> io::Result<usize> {
            admit!(self, Recvmsg);
            raw_net::recvmsg(fd, msg)
        }
        /// `sendmmsg(2)` of the first 32 of `msgs`: the count of messages sent.
        #[inline]
        #[track_caller]
        fn sendmmsg(&self, fd: BorrowedFd<'_>, msgs: &[SendMsg<'_>]) -> io::Result<usize> {
            admit!(self, Sendmmsg);
            raw_net::sendmmsg(fd, msgs)
        }
        /// `recvmmsg(2)` into the first 32 of `msgs`, filling each one's `meta`: the count of
        /// messages received.
        #[inline]
        #[track_caller]
        fn recvmmsg(&self, fd: BorrowedFd<'_>, msgs: &mut [RecvMsg<'_>]) -> io::Result<usize> {
            admit!(self, Recvmmsg);
            raw_net::recvmmsg(fd, msgs)
        }
        /// `recvmsg(2)` with `MSG_ERRQUEUE`: the next transmit stamp.
        #[inline]
        #[track_caller]
        fn recv_errqueue(&self, fd: BorrowedFd<'_>) -> io::Result<TxReport> {
            admit!(self, RecvErrqueue);
            raw_net::recv_errqueue(fd)
        }
        /// `getaddrinfo_a(3)` of `lookup`, `GAI_NOWAIT`, with no notification: hands it to glibc's
        /// resolver. A C library call, not a system call. Its answer is not trusted with the
        /// lookup's memory: glibc's own status for it is.
        #[inline]
        #[track_caller]
        fn getaddrinfo_a(&self, lookup: &NameLookup) -> io::Result<()> {
            admit!(self, GetaddrinfoA);
            lookup.start()
        }
        /// `gai_suspend(3)`: waits up to `timeout` for `lookup` to end. The one row that waits; the
        /// caller reads the lookup's status after it, whatever it answered.
        #[inline]
        #[track_caller]
        fn gai_suspend(&self, lookup: &NameLookup, timeout: Duration) -> io::Result<()> {
            admit!(self, GaiSuspend);
            lookup.suspend(timeout);
            Ok(())
        }
        /// `gai_cancel(3)` of `lookup`: `true` when it was cancelled, so glibc holds no pointer
        /// into it. Trusted: the **Lookups** promise.
        #[inline]
        #[track_caller]
        fn gai_cancel(&self, lookup: &NameLookup) -> io::Result<bool> {
            admit!(self, GaiCancel);
            Ok(lookup.cancel())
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
        /// `socket(2)` `AF_XDP`, non-blocking and close-on-exec.
        #[inline]
        #[track_caller]
        fn xdp_socket(&self) -> io::Result<OwnedFd> {
            admit!(self, XdpSocket);
            raw_net::xdp_socket()
        }
        /// `setsockopt(2)` `XDP_UMEM_REG`: registers `[addr, addr + len)` as the socket's UMEM,
        /// in aligned chunks of `chunk_size` bytes, `headroom` bytes kept free before each frame.
        ///
        /// # Safety
        /// `[addr, addr + len)` is mapped, and nothing reads or writes it through a reference
        /// while the socket, or one sharing its UMEM, is open: the kernel writes frames into it.
        #[inline]
        #[track_caller]
        unsafe fn xdp_umem_reg(&self, fd: BorrowedFd<'_>, addr: NonNull<u8>, len: usize, chunk_size: u32, headroom: u32) -> io::Result<()> {
            admit!(self, XdpUmemReg);
            // SAFETY: the caller's contract, passed on.
            unsafe { raw_net::xdp_umem_reg(fd, addr, len, chunk_size, headroom) }
        }
        /// `setsockopt(2)` of one ring's size (`XDP_RX_RING`, `XDP_TX_RING`,
        /// `XDP_UMEM_FILL_RING`, `XDP_UMEM_COMPLETION_RING`): makes the ring, of `entries` entries.
        #[inline]
        #[track_caller]
        fn xdp_ring_size(&self, fd: BorrowedFd<'_>, ring: XdpRing, entries: u32) -> io::Result<()> {
            admit!(self, XdpRingSize);
            raw_net::xdp_ring_size(fd, ring, entries)
        }
        /// `bind(2)` of an `AF_XDP` socket to `bind`'s queue of its interface, in its mode; with
        /// `shared`, on the UMEM of that bound socket and in that socket's mode (`XDP_SHARED_UMEM`
        /// alone: `bind`'s mode and need-wakeup are not passed).
        #[inline]
        #[track_caller]
        fn xdp_bind(&self, fd: BorrowedFd<'_>, bind: &XdpBind, shared: Option<BorrowedFd<'_>>) -> io::Result<()> {
            admit!(self, XdpBind);
            raw_net::xdp_bind(fd, bind, shared)
        }
        /// `NETDEV_CMD_BIND_RX` of dma-buf `dmabuf` to receive queues `queues` of interface
        /// `ifindex`, on a generic-netlink socket of its own: the binding's id, and the socket,
        /// which holds the binding until it is closed.
        ///
        /// # Safety
        ///
        /// As `Net::devmem_bind_rx`: while the binding lives the card may write the dma-buf's
        /// memory, which the caller keeps apart from Rust references.
        #[inline]
        #[track_caller]
        unsafe fn devmem_bind_rx(&self, ifindex: u32, queues: &[u32], dmabuf: BorrowedFd<'_>) -> io::Result<(u32, OwnedFd)> {
            admit!(self, DevmemBindRx);
            // SAFETY: the caller's contract, which is `raw_net::devmem_bind_rx`'s.
            unsafe { raw_net::devmem_bind_rx(ifindex, queues, dmabuf) }
        }
        /// `NETDEV_CMD_BIND_TX` of dma-buf `dmabuf` on interface `ifindex`, as `devmem_bind_rx`.
        #[inline]
        #[track_caller]
        fn devmem_bind_tx(&self, ifindex: u32, dmabuf: BorrowedFd<'_>) -> io::Result<(u32, OwnedFd)> {
            admit!(self, DevmemBindTx);
            raw_net::devmem_bind_tx(ifindex, dmabuf)
        }
        /// `sendmsg(2)` with `MSG_ZEROCOPY` of bytes `range` of the dma-buf send binding `binding`
        /// holds: the bytes the kernel took. Without `SO_ZEROCOPY` the kernel answers `EINVAL`.
        ///
        /// # Safety
        ///
        /// As `Net::send_devmem`: the socket's route offers scatter-gather (no TCP-MD5 or TCP-AO
        /// key, no `IPsec` without offload, the interface's `sg` on), or the kernel reads `range`
        /// as this program's addresses.
        #[inline]
        #[track_caller]
        unsafe fn send_devmem(&self, fd: BorrowedFd<'_>, binding: u32, range: Range<u64>) -> io::Result<usize> {
            admit!(self, SendDevmem);
            // SAFETY: the caller's contract, which is `raw_net::send_devmem`'s.
            unsafe { raw_net::send_devmem(fd, binding, range) }
        }
        /// `recvmsg(2)` with `MSG_SOCK_DEVMEM` into `buf`, appending the receive's fragments to
        /// `fragments`: the bytes received, copied and left in a dma-buf.
        #[inline]
        #[track_caller]
        fn recv_devmem(&self, fd: BorrowedFd<'_>, buf: &mut [u8], fragments: &mut Vec<DevmemFragment>) -> io::Result<usize> {
            admit!(self, RecvDevmem);
            raw_net::recv_devmem(fd, buf, fragments)
        }
        /// `setsockopt(2)` `SO_DEVMEM_DONTNEED` of `tokens`: the count of tokens freed.
        ///
        /// # Safety
        ///
        /// As `Net::devmem_dontneed`: each token is one the caller received on `fd` and still
        /// holds, given back once, and nothing reads its bytes after.
        #[inline]
        #[track_caller]
        unsafe fn devmem_dontneed(&self, fd: BorrowedFd<'_>, tokens: &[DevmemTokens]) -> io::Result<usize> {
            admit!(self, DevmemDontneed);
            // SAFETY: the caller's contract, which is `raw_net::devmem_dontneed`'s.
            unsafe { raw_net::devmem_dontneed(fd, tokens) }
        }
    };
}

pub(super) use net_rows;
