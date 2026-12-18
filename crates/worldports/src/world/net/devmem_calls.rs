//! `Net`'s devmem TCP calls: the bindings, the receive and the give-back.

/// Expands to `Net`'s devmem TCP calls. Each answers `Unsupported` on a part that does not serve
/// them.
macro_rules! devmem_calls {
    () => {
        /// Binds dma-buf `buf` to receive queues `queues` of the interface with index `ifindex`
        /// (`NETDEV_CMD_BIND_RX`, on a generic-netlink socket of the binding's own). Packets the
        /// card steers to those queues land in the dma-buf, past their headers, and a TCP socket
        /// reads them with [`Net::recv_devmem`]. The queues are restarted with the dma-buf as
        /// their memory; the binding ends when its socket is dropped.
        ///
        /// The card must split headers from payload (`ethtool -G <if> tcp-data-split on`) with a
        /// threshold of 0, and its driver must restart a queue over new memory; the program steers
        /// its flows to the queues (`ethtool -N`) itself.
        ///
        /// # Errors
        /// `PermissionDenied` (`EPERM`) without `CAP_NET_ADMIN`; `NotFound` for an interface this
        /// namespace cannot see; `Unsupported` (`EOPNOTSUPP`) for a driver that cannot restart a
        /// queue over other memory (the E810's `ice`); `InvalidInput` (`EINVAL`) with header
        /// split off or a non-zero split threshold, a descriptor that is not a dma-buf, or no
        /// queues; `ERANGE` for a queue past the interface's count; `EEXIST` for a queue already
        /// bound, or an interface with an XDP program; `EBUSY` for a queue an `AF_XDP` socket
        /// holds; `EBADF` for a closed descriptor. A netlink refusal: the code is read with
        /// [`errno_of`](crate::errno_of), and the kernel's words, when it gives any, are a
        /// [`NetlinkRefusal`](crate::NetlinkRefusal) inside.
        ///
        /// # Safety
        ///
        /// While the binding lives, and until every fragment it delivered is given back, the card
        /// may write any byte of the dma-buf's memory that no receive has lent to the program as a
        /// fragment. No Rust reference points into that memory meanwhile, through any mapping of
        /// the dma-buf or of the memory it was made from (a udmabuf's memfd).
        #[expect(unsafe_code, reason = "a contract: the bind arms a card to write the dma-buf's memory")]
        unsafe fn devmem_bind_rx<F: AsDescriptor<Self>, K>(&self, ifindex: u32, queues: &[u32], buf: &DmaBuf<F, K>) -> io::Result<DevmemBinding<Self::ReceivedFd>> {
            let _ = (ifindex, queues, buf);
            Err(unsupported())
        }

        /// Binds dma-buf `buf` for devmem sends on the interface with index `ifindex`
        /// (`NETDEV_CMD_BIND_TX`, on a generic-netlink socket of the binding's own). The binding
        /// ends when its socket is dropped.
        ///
        /// The kernel asks no capability of this bind.
        ///
        /// # Errors
        /// `NotFound` for an interface this namespace cannot see; `Unsupported` (`EOPNOTSUPP`)
        /// for a card that cannot send from device memory (the E810's `ice`, the loopback);
        /// `InvalidInput` (`EINVAL`) for a descriptor that is not a dma-buf; `EBADF` for a closed
        /// descriptor. A netlink refusal: the code is read with [`errno_of`](crate::errno_of),
        /// and the kernel's words, when it gives any, are a [`NetlinkRefusal`](crate::NetlinkRefusal)
        /// inside.
        fn devmem_bind_tx<F: AsDescriptor<Self>, K>(&self, ifindex: u32, buf: &DmaBuf<F, K>) -> io::Result<DevmemBinding<Self::ReceivedFd>> {
            let _ = (ifindex, buf);
            Err(unsupported())
        }

        /// Sends bytes `range` of the dma-buf that send binding `binding` holds, on TCP connection
        /// `s` (`sendmsg(2)` with `MSG_ZEROCOPY` and an `SCM_DEVMEM_DMABUF` control message naming
        /// the binding): the bytes the kernel took, perhaps fewer than asked; `Ok(None)` while the
        /// send buffer is full. The card reads the bytes from the dma-buf as it sends them, and
        /// the error queue reports each send done ([`TxReport::ZeroCopyDone`], read with
        /// [`Net::recv_errqueue`]); bytes written into the range before that report may be the
        /// ones sent.
        ///
        /// `s` must have [`SockOpt::ZeroCopy`] on, and its route must leave through the interface
        /// the binding was made for ([`Net::devmem_bind_tx`]).
        ///
        /// The kernel does not tie a binding to the socket or the process that made it: an id
        /// another process bound on the same device sends from that process's dma-buf.
        ///
        /// # Errors
        /// `InvalidInput` for an empty range, asked of no kernel; `InvalidInput` (`EINVAL`) for a
        /// socket without [`SockOpt::ZeroCopy`] or an id naming no send binding; `ENODEV` for a
        /// route through another interface; `EFAULT` for a range past the dma-buf's end;
        /// otherwise as `sendmsg(2)`. The code is read with [`errno_of`](crate::errno_of).
        ///
        /// # Safety
        ///
        /// The socket's route offers scatter-gather, so the kernel reads `range` from the
        /// dma-buf. Without it the kernel copies `range` from the program's own addresses and
        /// sends those bytes: a TCP-MD5 or TCP-AO key on `s` takes the socket's own
        /// scatter-gather away, as does a route through `IPsec` without offload, leaving the
        /// interface's (`ethtool -K <if> sg off` removes that). So `s` holds no TCP-MD5 or
        /// TCP-AO key, its route carries no `IPsec` transform the card does not offload, and the
        /// interface's scatter-gather is on. A TCP-MD5 key on a devmem send has also been seen
        /// to crash the kernel (7.0) while it hashes the dma-buf's bytes.
        #[expect(unsafe_code, reason = "a contract: without scatter-gather the kernel reads the range as the program's addresses")]
        unsafe fn send_devmem(&self, s: &Self::TcpStream, binding: &DevmemBinding<Self::ReceivedFd>, range: Range<u64>) -> io::Result<Option<usize>> {
            let _ = (s, binding, range);
            Err(unsupported())
        }

        /// Receives from TCP connection `s` with devmem (`recvmsg(2)`, `MSG_SOCK_DEVMEM`):
        /// headers and any bytes not in a dma-buf are copied into `buf`, and each piece of the
        /// stream, copied or left in a bound dma-buf, is appended to `fragments`, in order. The
        /// answer is the bytes received, both kinds; `Ok(Some(0))` is the peer's orderly close,
        /// and `Ok(None)` nothing yet. A receive answers either copied bytes or devmem pieces,
        /// never both kinds of packet: bytes that arrived on a queue not bound come as one
        /// [`DevmemFragment::Linear`]. One receive answers at most 64 fragments. Every
        /// [`DevmemFragment::DmaBuf`] holds its bytes until its token is given back with
        /// [`Net::devmem_dontneed`].
        ///
        /// # Errors
        /// As `recvmsg(2)`.
        fn recv_devmem(&self, s: &Self::TcpStream, buf: &mut [u8], fragments: &mut Vec<DevmemFragment>) -> io::Result<Option<usize>> {
            let _ = (s, buf, fragments);
            Err(unsupported())
        }

        /// Gives the bytes of `tokens` back to the kernel (`SO_DEVMEM_DONTNEED`), which can then
        /// fill them again: the number of tokens it freed.
        ///
        /// # Errors
        /// `InvalidInput` (`EINVAL`) for more than 128 runs (`MAX_DONTNEED_TOKENS`); `ENOMEM`.
        ///
        /// # Safety
        ///
        /// Each token names no fragment of `s`, or one a receive on `s` answered
        /// ([`DevmemFragment::DmaBuf`]'s `token`) that the caller holds and gives back here once;
        /// nothing reads that fragment's bytes after the call, through any mapping, since the card
        /// may then write them again. Tokens are the socket's own small numbers: one copied from
        /// another socket, or one already given back, can name a fragment someone else holds.
        #[expect(unsafe_code, reason = "a contract: a give-back ends the right to a fragment's bytes")]
        unsafe fn devmem_dontneed(&self, s: &Self::TcpStream, tokens: &[DevmemTokens]) -> io::Result<usize> {
            let _ = (s, tokens);
            Err(unsupported())
        }
    };
}

pub(super) use devmem_calls;
