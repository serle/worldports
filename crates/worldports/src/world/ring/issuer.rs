//! What discipline a ring is entered under: by any thread ([`AnyThread`]), only by the thread that
//! made it ([`SingleIssuer`]), or by any thread, which then polls the device for completions
//! ([`Polled`]). It is a type parameter of the ring, so a call only a single-issuer ring offers is
//! a compile error on the others.

use core::{convert::Infallible, fmt};
use std::io;

#[cfg(doc)]
use super::RingOp;
use crate::world::LocalOnly;

mod sealed {
    /// Only this crate's issuers.
    pub trait Sealed {}
}

/// A ring's issuer discipline: [`AnyThread`], [`SingleIssuer`] or [`Polled`]. Sealed.
///
/// The ring and what it lends (its slots, fixed files and completions) carry it, and are `Send`
/// and `Sync` as it is: those of a [`SingleIssuer`] ring stay on their thread.
pub trait RingIssuer: sealed::Sealed + fmt::Debug + 'static {
    /// Whether only the thread that made the ring may enter it.
    const SINGLE: bool;
}

/// Any thread may enter the ring, one at a time: the ring every
/// [`Os::ring_setup`](crate::Os::ring_setup) makes.
#[derive(Debug)]
pub enum AnyThread {}

/// Only the thread that made the ring enters it (`IORING_SETUP_SINGLE_ISSUER`).
///
/// The kernel runs the ring's completion work only when that thread asks for completions
/// (`IORING_SETUP_DEFER_TASKRUN`). Made by
/// [`Os::ring_setup_single_issuer`](crate::Os::ring_setup_single_issuer), with 32-byte
/// completions: what an `io_uring` zero-copy receive needs.
///
/// The ring and everything it lends stay on that thread: each is [`LocalOnly`], so sending one
/// to another thread does not compile.
///
/// ```compile_fail,E0277
/// use std::{io, thread};
///
/// use worldports::{Os, RingConfig, World};
///
/// fn elsewhere<W: World>(w: &W) -> io::Result<()> {
///     let mut ring = w.os().ring_setup_single_issuer(RingConfig::default())?;
///     let w = w.clone();
///     thread::spawn(move || w.os().ring_submit(&mut ring)); // the ring cannot be sent
///     Ok(())
/// }
/// ```
///
/// Code that sends one all the same (an `unsafe impl Send` around it) has each call refused with
/// [`OtherIssuer`] before the kernel is asked, where the kernel would answer `EEXIST`, and its
/// drop cannot enter the ring to drain it: the ring is released only with nothing in flight, and
/// otherwise kept for good (reported as `Leaked::Ring`), with everything registered on it.
#[derive(Debug)]
pub struct SingleIssuer(LocalOnly, Infallible);

/// Any thread may enter the ring, one at a time, and an enter polls the device for completions
/// instead of waiting for its interrupt (`IORING_SETUP_IOPOLL`).
///
/// Made by [`Os::ring_setup_polled`](crate::Os::ring_setup_polled). It runs only what a device
/// can be polled for: reads and writes ([`RingOp::read`], [`RingOp::read_fixed`] and their
/// writes), the NVMe operations, and [`RingOp::nop`]. The file is a block device, an NVMe
/// namespace's character device, or a regular file opened with `O_DIRECT`, on a drive that has
/// poll queues. Anything else is refused with a [`PolledRefusal`] before the kernel is asked.
///
/// A wait on it spins: it polls the device until the completions are there or the deadline
/// passes, and never sleeps. [`Os::ring_next`](crate::Os::ring_next) polls too while anything is
/// in flight.
#[derive(Debug)]
pub enum Polled {}

impl sealed::Sealed for AnyThread {}
impl sealed::Sealed for SingleIssuer {}
impl sealed::Sealed for Polled {}
impl RingIssuer for AnyThread {
    const SINGLE: bool = false;
}
impl RingIssuer for SingleIssuer {
    const SINGLE: bool = true;
}
impl RingIssuer for Polled {
    const SINGLE: bool = false;
}

/// The refusal of a call on a single-issuer ring from a thread other than the one that made it,
/// inside an `io::Error` of kind `PermissionDenied`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a single-issuer ring is entered only from the thread that made it")]
pub struct OtherIssuer;

/// Why a [`Polled`] ring refused a file or an operation, inside an `io::Error` of kind
/// `Unsupported`.
///
/// ```
/// use std::io;
///
/// use worldports::PolledRefusal;
///
/// /// Whether a drive without poll queues is why `e` was answered: use an ordinary ring.
/// fn needs_an_ordinary_ring(e: &io::Error) -> bool {
///     e.get_ref().and_then(|e| e.downcast_ref()) == Some(&PolledRefusal::NoPollQueues)
/// }
/// assert!(needs_an_ordinary_ring(&PolledRefusal::NoPollQueues.into()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PolledRefusal {
    /// The file is on no drive with poll queues (its `queue/io_poll` is not 1): a kernel takes a
    /// read of it and answers `EOPNOTSUPP`, if at all, only at some later enter.
    #[error("the file is on no drive with poll queues: use an ordinary ring, or give the driver poll queues (`nvme.poll_queues`)")]
    NoPollQueues,
    /// The operation has no completion a device can be polled for.
    #[error("a polled ring runs reads, writes, NVMe commands and no-ops only")]
    Operation,
}

impl From<PolledRefusal> for io::Error {
    fn from(why: PolledRefusal) -> Self {
        Self::new(io::ErrorKind::Unsupported, why)
    }
}
