//! `AF_XDP`: the socket, the registration of its memory, the sizes of its rings and its bind.
//! The rings themselves are mapped with `mmap` and read with no call.

use core::ptr::NonNull;
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
};

use super::{check, owned, socklen};
use worldports::{XdpBind, XdpMode};

/// One of the four rings of an `AF_XDP` socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum XdpRing {
    /// The rx ring: descriptors of the frames that arrived.
    Rx,
    /// The tx ring: descriptors of the frames to send.
    Tx,
    /// The fill ring: addresses of chunks to receive into.
    Fill,
    /// The completion ring: addresses of chunks whose frames were sent.
    Completion,
}

impl XdpRing {
    /// The socket option that sizes the ring.
    const fn option(self) -> libc::c_int {
        match self {
            Self::Rx => libc::XDP_RX_RING,
            Self::Tx => libc::XDP_TX_RING,
            Self::Fill => libc::XDP_UMEM_FILL_RING,
            Self::Completion => libc::XDP_UMEM_COMPLETION_RING,
        }
    }

    /// Returns the file offset the ring is mapped at (`XDP_PGOFF_RX_RING`, `XDP_PGOFF_TX_RING`,
    /// `XDP_UMEM_PGOFF_FILL_RING`, `XDP_UMEM_PGOFF_COMPLETION_RING`).
    #[must_use]
    pub const fn map_offset(self) -> u64 {
        match self {
            Self::Rx => 0,
            Self::Tx => 0x8000_0000,
            Self::Fill => 0x1_0000_0000,
            Self::Completion => 0x1_8000_0000,
        }
    }
}

/// `socket(2)` `AF_XDP`, non-blocking and close-on-exec.
pub(crate) fn xdp_socket() -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::socket(libc::AF_XDP, libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}

/// `setsockopt(2)` `XDP_UMEM_REG`: registers `[addr, addr + len)` as the socket's UMEM, in
/// aligned chunks of `chunk_size` bytes with `headroom` bytes kept free before each frame.
///
/// # Safety
/// `[addr, addr + len)` is mapped, and nothing reads or writes it through a reference while
/// the socket or one sharing its UMEM is open: the kernel writes frames into it.
pub(crate) unsafe fn xdp_umem_reg(fd: BorrowedFd<'_>, addr: NonNull<u8>, len: usize, chunk_size: u32, headroom: u32) -> io::Result<()> {
    let reg = libc::xdp_umem_reg {
        addr: addr.as_ptr().addr() as u64,
        len: len as u64,
        chunk_size,
        headroom,
        flags: 0,
        tx_metadata_len: 0,
    };
    // SAFETY: `reg` is a live `xdp_umem_reg` of the length passed; the range it names is the
    // caller's contract.
    check(unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_XDP, libc::XDP_UMEM_REG, (&raw const reg).cast(), socklen(size_of::<libc::xdp_umem_reg>())) })?;
    Ok(())
}

/// `setsockopt(2)` of one ring's size: makes the ring, of `entries` entries.
pub(crate) fn xdp_ring_size(fd: BorrowedFd<'_>, ring: XdpRing, entries: u32) -> io::Result<()> {
    // SAFETY: `entries` is a live `u32` of the length passed.
    check(unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_XDP, ring.option(), (&raw const entries).cast(), socklen(size_of::<u32>())) })?;
    Ok(())
}

/// `bind(2)` of an `AF_XDP` socket to `bind`'s queue of its interface, in its mode; with
/// `shared`, on the UMEM of that bound socket and in that socket's mode (`XDP_SHARED_UMEM`
/// alone: `bind`'s mode and need-wakeup are not passed).
pub(crate) fn xdp_bind(fd: BorrowedFd<'_>, bind: &XdpBind, shared: Option<BorrowedFd<'_>>) -> io::Result<()> {
    // A socket that shares a UMEM takes no flag of its own: the kernel refuses one (`EINVAL`)
    // and binds it in the mode of the socket it shares with.
    let flags = if shared.is_some() {
        libc::XDP_SHARED_UMEM
    } else {
        let mode = match bind.mode {
            XdpMode::Copy => libc::XDP_COPY,
            XdpMode::ZeroCopy => libc::XDP_ZEROCOPY,
            XdpMode::DriversChoice => 0,
        };
        if bind.need_wakeup { mode | libc::XDP_USE_NEED_WAKEUP } else { mode }
    };
    let addr = libc::sockaddr_xdp {
        sxdp_family: u16::try_from(libc::AF_XDP).expect("invariant: an address family fits `sa_family_t`"),
        sxdp_flags: flags,
        sxdp_ifindex: bind.ifindex,
        sxdp_queue_id: bind.queue,
        sxdp_shared_umem_fd: shared.map_or(0, |s| s.as_raw_fd().cast_unsigned()),
    };
    // SAFETY: `addr` is a live `sockaddr_xdp` of the length passed.
    check(unsafe { libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), socklen(size_of::<libc::sockaddr_xdp>())) })?;
    Ok(())
}
