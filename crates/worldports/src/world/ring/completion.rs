//! [`Completion`]: one finished operation, lent by `Os::ring_next` until it is dropped.

use std::io;

use super::{FixedFile, NvmeCompletion, Slot};
use crate::world::{Readiness, RecvMeta, Token};

/// One completion of a ring operation, lent by `Os::ring_next` until it is dropped.
///
/// It borrows the ring, so no other ring call compiles while it lives, and its drop moves the
/// completion queue past it and returns its slot to a pool, unless the program took the slot with
/// [`Completion::take_slot`].
///
/// ```compile_fail,E0499
/// use worldports::{Os, RingOf, World};
///
/// fn two<W: World>(w: &W, ring: &mut RingOf<W>) -> std::io::Result<()> {
///     let os = w.os();
///     let a = os.ring_next(ring)?;
///     let b = os.ring_next(ring)?;
///     drop((a, b));
///     Ok(())
/// }
/// ```
pub trait Completion {
    /// Returns the token the operation was pushed with.
    fn token(&self) -> Token;
    /// Returns the bytes moved (or a fixed-file index, or a count, as the operation answers), or
    /// the operation's error: `ECANCELED` for one cancelled, `TimedOut` for a timeout that fired.
    ///
    /// # Errors
    ///
    /// The operation's error, as its system call would answer it.
    fn result(&self) -> io::Result<usize>;
    /// Returns a receive's or a read's bytes, in its slot; empty for any other operation.
    fn bytes(&self) -> &[u8];
    /// Returns what arrived beside a `recv_msg`'s bytes.
    fn meta(&self) -> Option<&RecvMeta>;
    /// Returns what a `poll_add` or `poll_multishot` found ready.
    fn readiness(&self) -> Option<Readiness>;
    /// Returns an NVMe operation's status and result words.
    fn nvme(&self) -> Option<NvmeCompletion>;
    /// Returns whether the multishot operation will complete again.
    fn more(&self) -> bool;
    /// Returns whether a receive ended because its pool had no slot: back-pressure, to be
    /// re-armed once completions have returned their slots.
    fn no_buffers(&self) -> bool;
    /// Takes the completion's slot as a claim, its bytes kept, to fill a reply into; `None` the
    /// second time, or when the operation held no slot.
    fn take_slot(&mut self) -> Option<Slot>;
    /// Takes an accepted socket's fixed file; `None` the second time. A fixed file not taken is
    /// unregistered when the completion drops.
    fn take_fixed_file(&mut self) -> Option<FixedFile>;
}
