//! `Booked`: the contract between a value that stands for a booked range of memory and the poster
//! that hands the range to a device.
//!
//! A posting verb (an RDMA receive, an `AF_XDP` fill, an `io_uring` fixed write, a kernel launch)
//! hands a range to a device, and the device hands it back at its completion. Two parties are
//! needed to make that sound. The memory's owner knows the range stays reserved and reachable; the
//! poster knows when the device has stopped. `Booked` is where each states its half.

/// A value standing for a range of memory booked for a device: reserved in one direction, valid
/// under one parent, and reachable until it is taken back or abandoned.
///
/// A poster's own seam trait names the address form its library needs (`unsafe trait Segment:
/// Booked` gives an SGE, `unsafe trait XdpBuffer: Booked` an `AF_XDP` frame), and checks the
/// direction and the target by type. `Booked` holds what every poster shares: the marking order.
///
/// ```
/// use worldports::{Booked, conformance::Booking};
///
/// /// A poster whose library takes a range only when `accepts` says so.
/// fn post<B: Booked>(mut part: B, accepts: bool) -> Result<B, B> {
///     // The poster's own table accepted the part: mark it before the library sees it.
///     part.mark_posted();
///     if accepts {
///         Ok(part)
///     } else {
///         // Refused: unmark it and hand it back in the error, unposted.
///         part.unpost();
///         Err(part)
///     }
/// }
///
/// // SAFETY: the booking goes to `post`, which hands nothing to a device.
/// let (part, ledger) = unsafe { Booking::new(4096) };
/// let refused = post(part, false).expect_err("refused");
/// assert!(!refused.is_posted());
/// let posted = post(refused, true).expect("accepted");
/// posted.hand_back();
/// assert_eq!(ledger.handed_back(), 1);
/// ```
///
/// # Safety
///
/// The contract runs both ways.
///
/// **The implementer** promises that while a value exists:
///
/// - the range is booked in the direction the value states, until the value is taken back or
///   abandoned;
/// - the addresses its seam trait answers are valid only under the parent the value names (a
///   protection domain's identity, a context's, a ring's), and that parent's identity is answered
///   with them;
/// - the memory behind the range stays reachable for that long. A value posted and then
///   abandoned leaves its range booked for good: its memory is never released, only leaked.
///
/// **The poster** promises, for every value it posts:
///
/// - it checks the direction and the target by type, and the parent identity at the post;
/// - it calls [`mark_posted`](Booked::mark_posted) after its own table accepts the value and
///   before the library call that lets the device see the range;
/// - if the library then refuses, it calls [`unpost`](Booked::unpost) and hands the value back in
///   the error, unposted;
/// - it hands a posted value back exactly once, and only on the device's word: a completion the
///   device reported, a flush the device performed, or a queue destroy the device acknowledged
///   before the call returned. Any other end (a table dropped, a poster dropped with work out, a
///   completion the library made up without the device) is an abandon: the value is dropped
///   still posted.
#[expect(unsafe_code, reason = "the posting seam's contract is a promise on both sides")]
pub unsafe trait Booked {
    /// Marks the value posted: from here a device may use its range. One-way except through
    /// [`unpost`](Booked::unpost).
    fn mark_posted(&mut self);

    /// Clears the mark of a value the library refused, so it can be handed back unposted.
    fn unpost(&mut self);
}
