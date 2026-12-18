//! `Net`'s reads of what a socket knows of itself and of its peer.

/// Expands to `Net`'s reads of one socket's facts: its own, its addresses and its peer's
/// credentials.
macro_rules! socket_calls {
    () => {
        fallible! {
            /// Returns what the socket reports about itself.
            ///
            /// # Errors
            /// As `getsockopt(2)`.
            fn sock_info(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<SockInfo>;
            /// Returns the socket's own address.
            ///
            /// # Errors
            /// As `getsockname(2)`.
            fn local_addr(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<NetAddr>;
            /// Returns the connected peer's address.
            ///
            /// # Errors
            /// As `getpeername(2)`.
            fn peer_addr(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<NetAddr>;
            /// Returns the process and the user at the other end of a connected Unix socket, as
            /// the kernel recorded them when the connection was made (`SO_PEERCRED`): the peer
            /// cannot change them, and they stay when it exits.
            ///
            /// An accepted socket names the process that connected, and a connecting one the
            /// process that listens. Both ends of a `socketpair(2)` name the process that made
            /// the pair, in a forked child too. A listening socket names its own process.
            ///
            /// The process ID may be another process's by now, if the peer has exited: to hold
            /// on to the peer itself, use [`Os::peer_pidfd`](crate::Os::peer_pidfd).
            ///
            /// # Errors
            /// As `getsockopt(2)`; `ENODATA` for a socket with no peer recorded, which is any that
            /// is not Unix or not connected. The kernel answers those with a user ID of -1,
            /// which is never handed out as a user.
            fn peer_credentials(&self, s: &(impl AsSocket<Self> + ?Sized)) -> io::Result<PeerCredentials>;
        }
    };
}

pub(super) use socket_calls;
