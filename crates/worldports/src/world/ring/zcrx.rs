//! `io_uring` zero-copy receive: an interface queue registered with a single-issuer ring
//! ([`ZcrxQueue`]), its shape ([`ZcrxConfig`]), and the buffers its receives lend ([`ZcrxBuf`]).
//!
//! The card writes packets' payloads straight into the queue's area; a receive's completion
//! lends one piece of it, and the program gives the piece back to the queue's refill ring when
//! it is done. A buffer is a claim like a slot: it names a piece of the area only its ring can
//! reach, and only that ring's receive mints it, so the right to the bytes never comes from
//! numbers alone.

use core::{fmt, num::NonZeroU64};

use super::RingId;
use crate::world::LocalOnly;

/// The shape of an `io_uring` zero-copy receive queue: which receive queue of which interface,
/// and how many buffers its refill ring holds.
///
/// ```
/// use worldports::ZcrxConfig;
///
/// let cfg = ZcrxConfig { ifindex: 3, rxq: 1, ..ZcrxConfig::default() };
/// assert_eq!(cfg.refill_entries, 4096);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZcrxConfig {
    /// The interface's index.
    pub ifindex: u32,
    /// The receive queue, of the interface's receive queues.
    pub rxq: u32,
    /// The refill ring's entries: the kernel rounds up to a power of two.
    pub refill_entries: u32,
}

impl Default for ZcrxConfig {
    fn default() -> Self {
        Self {
            ifindex: 0,
            rxq: 0,
            refill_entries: 4096,
        }
    }
}

/// An interface queue registered with a ring for zero-copy receives
/// ([`Os::ring_zcrx_register`](crate::Os::ring_zcrx_register)): what a
/// [`RingOp::recv_zc`](crate::RingOp::recv_zc) names. It lives as long as its ring.
#[derive(PartialEq, Eq)]
pub struct ZcrxQueue {
    pub(super) ring: NonZeroU64,
    pub(super) id: u32,
    pub(super) local: LocalOnly,
}

impl ZcrxQueue {
    /// Returns the name of the ring the queue is registered with.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }

    /// Returns the kernel's id for the queue's registration (`zcrx_id`).
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }
}

impl fmt::Debug for ZcrxQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ZcrxQueue({} of ring {})", self.id, self.ring)
    }
}

/// A piece of a zero-copy receive queue's area that a receive lent: `len` bytes at `offset`
/// in the area.
///
/// Taken from a completion ([`Completion::take_zcrx`](crate::Completion::take_zcrx)),
/// read with [`Os::ring_zcrx_bytes`](crate::Os::ring_zcrx_bytes), and given back with
/// [`Os::ring_zcrx_refill`](crate::Os::ring_zcrx_refill), after which the card may write it again.
/// A buffer dropped without the give-back is lost to the queue until the ring is dropped. Lost
/// buffers are not counted: a buffer is a plain value with no way back to its ring, so its drop
/// cannot tell the ring, and a count would cost every buffer a reference. The kernel takes them
/// all back when it tears the queue down.
#[must_use = "a buffer is given back to its queue, or lost to it"]
#[derive(PartialEq, Eq)]
pub struct ZcrxBuf {
    pub(super) ring: NonZeroU64,
    pub(super) queue: u32,
    pub(super) offset: u64,
    pub(super) len: u32,
    pub(super) local: LocalOnly,
}

impl ZcrxBuf {
    /// Returns the name of the ring whose queue lent the buffer.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }

    /// Returns where the buffer starts in its queue's area.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the buffer's length in bytes.
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.len
    }

    /// Returns whether the buffer holds no byte.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for ZcrxBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ZcrxBuf({} bytes at {} of queue index {}, ring {})", self.len, self.offset, self.queue, self.ring)
    }
}
