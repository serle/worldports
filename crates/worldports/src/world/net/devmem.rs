//! The values of devmem TCP: a dma-buf bound to an interface's queues, the pieces a receive
//! answers, and the tokens given back.

/// A dma-buf bound to an interface's queues for devmem TCP (`NETDEV_CMD_BIND_RX` or
/// `NETDEV_CMD_BIND_TX`).
///
/// The binding lives as long as the netlink socket that made it: the kernel ends it when every
/// copy of the socket is closed, and the queues then stop reporting the dma-buf
/// (`QueueBindings::dmabuf`). The socket is closed on `exec` but not on `fork`: a child forked
/// while the binding lived holds a copy until it exits or execs, and the queues stay bound
/// until then, so a rebind meanwhile answers `EEXIST`. `id` is the kernel's name for the
/// binding: a receive's fragments carry it, and a devmem send names it.
#[derive(Debug)]
pub struct DevmemBinding<F> {
    id: u32,
    socket: F,
}

impl<F> DevmemBinding<F> {
    /// Returns the binding the kernel named `id`, held by `socket`.
    #[must_use]
    pub const fn new(id: u32, socket: F) -> Self {
        Self { id, socket }
    }

    /// Returns the kernel's name for the binding.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    /// Returns the netlink socket that holds the binding.
    #[must_use]
    pub const fn socket(&self) -> &F {
        &self.socket
    }

    /// Returns the netlink socket that holds the binding; dropping it ends the binding.
    #[must_use]
    pub fn into_socket(self) -> F {
        self.socket
    }
}

/// One piece of a devmem receive, in the stream's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DevmemFragment {
    /// `len` bytes the kernel copied into the receive's buffer, after the ones copied before
    /// (`SO_DEVMEM_LINEAR`): a packet's headers, or a packet that did not land in the dma-buf.
    Linear {
        /// The bytes copied.
        len: u32,
    },
    /// `len` bytes at `offset` in the dma-buf bound as `binding` (`SO_DEVMEM_DMABUF`). The
    /// kernel keeps the bytes there until `token` is given back with
    /// [`Net::devmem_dontneed`](crate::Net::devmem_dontneed).
    DmaBuf {
        /// Where the bytes start in the dma-buf.
        offset: u64,
        /// The bytes.
        len: u32,
        /// The token that gives the bytes back.
        token: u32,
        /// The binding's id ([`DevmemBinding::id`]). It names a live binding only while the
        /// fragment's token is held: the kernel reuses an id once its binding is gone.
        binding: u32,
    },
}

/// A run of `count` tokens from `start`, given back to the kernel (`struct dmabuf_token`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct DevmemTokens {
    /// The first token.
    pub start: u32,
    /// How many tokens, from `start`.
    pub count: u32,
}

impl DevmemTokens {
    /// Returns the one token `token`.
    #[must_use]
    pub const fn one(token: u32) -> Self {
        Self { start: token, count: 1 }
    }
}
