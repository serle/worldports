//! A fake [`Booked`] range that checks the order a poster marks it in, for posters' own tests.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::Booked;

/// A booked range that holds no memory and checks a poster's half of [`Booked`]'s contract.
///
/// It panics on a mark of a value already posted (a post twice), on an `unpost` of a value not
/// posted, and on a hand-back of a value not posted. A value dropped while posted is counted as
/// abandoned; its [`BookingLedger`] counts every post, refusal, hand-back and abandon, so a test
/// can say what the poster did.
///
/// ```
/// use worldports::{Booked, conformance::Booking};
///
/// // SAFETY: the booking goes to no poster: the test marks it by hand.
/// let (mut part, ledger) = unsafe { Booking::new(64) };
/// part.mark_posted();
/// drop(part); // a poster dropped with the part out
/// assert_eq!((ledger.posted(), ledger.abandoned()), (1, 1));
/// ```
///
/// ```should_panic
/// use worldports::{Booked, conformance::Booking};
///
/// // SAFETY: as above.
/// let (mut part, _) = unsafe { Booking::new(64) };
/// part.mark_posted();
/// part.mark_posted(); // posted twice
/// ```
#[derive(Debug)]
pub struct Booking {
    len: usize,
    posted: bool,
    ledger: BookingLedger,
}

/// What a poster did with the [`Booking`]s that share it: counts of posts, refusals, hand-backs
/// and abandons.
#[derive(Clone, Debug, Default)]
pub struct BookingLedger(Arc<Counts>);

/// The ledger's counts.
#[derive(Debug, Default)]
struct Counts {
    posted: AtomicUsize,
    unposted: AtomicUsize,
    handed_back: AtomicUsize,
    abandoned: AtomicUsize,
}

impl Booking {
    /// Returns a booked range of `len` bytes, not posted, and the ledger it reports to.
    ///
    /// # Safety
    ///
    /// A `Booking` holds no memory, yet it is a [`Booked`]: a poster that takes it may believe a
    /// range stands behind it. No device may see memory on the booking's account alone: it goes
    /// to a poster under test that hands nothing to a device, or the memory posted beside it is
    /// covered by a promise of its own (the `unsafe` call that names that memory).
    #[expect(unsafe_code, reason = "a contract: a fake that stands for no memory is handed only where no memory is taken on its word")]
    #[must_use]
    pub unsafe fn new(len: usize) -> (Self, BookingLedger) {
        let ledger = BookingLedger::default();
        // SAFETY: the caller's promise, which covers this booking too.
        (unsafe { Self::on(&ledger, len) }, ledger)
    }

    /// Returns another range of `len` bytes, not posted, reporting to `ledger`.
    ///
    /// # Safety
    ///
    /// As [`Booking::new`].
    #[expect(unsafe_code, reason = "a contract: a fake that stands for no memory is handed only where no memory is taken on its word")]
    #[must_use]
    pub unsafe fn on(ledger: &BookingLedger, len: usize) -> Self {
        Self {
            len,
            posted: false,
            ledger: ledger.clone(),
        }
    }

    /// Returns the range's length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns whether the range is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns whether the range is marked posted.
    #[must_use]
    pub const fn is_posted(&self) -> bool {
        self.posted
    }

    /// Takes the range back on the device's word: the poster's hand-back.
    ///
    /// # Panics
    ///
    /// If the range is not posted: a poster hands back only what it posted.
    pub fn hand_back(mut self) {
        assert!(self.posted, "a hand-back of a range that is not posted");
        self.posted = false;
        self.ledger.0.handed_back.fetch_add(1, Ordering::Relaxed);
    }
}

// SAFETY: a `Booking` holds no memory and names no parent, so no address it could answer is ever
// used by a device; it only checks the order of the poster's marks.
#[expect(unsafe_code, reason = "a fake that implements the posting seam's contract")]
unsafe impl Booked for Booking {
    fn mark_posted(&mut self) {
        assert!(!self.posted, "a range posted twice");
        self.posted = true;
        self.ledger.0.posted.fetch_add(1, Ordering::Relaxed);
    }

    fn unpost(&mut self) {
        assert!(self.posted, "an unpost of a range that is not posted");
        self.posted = false;
        self.ledger.0.unposted.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for Booking {
    fn drop(&mut self) {
        if self.posted {
            self.ledger.0.abandoned.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl BookingLedger {
    /// Returns how many times a range was marked posted.
    #[must_use]
    pub fn posted(&self) -> usize {
        self.0.posted.load(Ordering::Relaxed)
    }

    /// Returns how many posts were refused and unmarked.
    #[must_use]
    pub fn unposted(&self) -> usize {
        self.0.unposted.load(Ordering::Relaxed)
    }

    /// Returns how many posted ranges were handed back.
    #[must_use]
    pub fn handed_back(&self) -> usize {
        self.0.handed_back.load(Ordering::Relaxed)
    }

    /// Returns how many ranges were dropped while posted.
    #[must_use]
    pub fn abandoned(&self) -> usize {
        self.0.abandoned.load(Ordering::Relaxed)
    }

    /// Returns how many posted ranges are neither handed back, refused nor abandoned: still out.
    #[must_use]
    pub fn out(&self) -> usize {
        self.posted() - self.unposted() - self.handed_back() - self.abandoned()
    }
}

#[cfg(test)]
mod tests {
    #![expect(unsafe_code, reason = "fakes made for tests that hand them to no poster")]

    use super::{Booking, BookingLedger};
    use crate::Booked;

    /// A booking the test marks by hand.
    fn booking(len: usize) -> (Booking, BookingLedger) {
        // SAFETY: the booking goes to no poster.
        unsafe { Booking::new(len) }
    }

    #[test]
    fn a_refused_post_is_unmarked_and_counted() {
        let (mut part, ledger) = booking(8);
        part.mark_posted();
        part.unpost();
        assert!(!part.is_posted());
        assert_eq!((ledger.posted(), ledger.unposted(), ledger.out()), (1, 1, 0));
    }

    #[test]
    fn a_posted_range_is_out_until_handed_back() {
        let (mut part, ledger) = booking(8);
        // SAFETY: as `booking`.
        let mut other = unsafe { Booking::on(&ledger, 16) };
        part.mark_posted();
        other.mark_posted();
        assert_eq!(ledger.out(), 2);
        part.hand_back();
        drop(other);
        assert_eq!((ledger.handed_back(), ledger.abandoned(), ledger.out()), (1, 1, 0));
    }

    #[test]
    #[should_panic(expected = "an unpost of a range that is not posted")]
    fn an_unpost_without_a_post_panics() {
        let (mut part, _) = booking(8);
        part.unpost();
    }

    #[test]
    #[should_panic(expected = "a hand-back of a range that is not posted")]
    fn a_hand_back_without_a_post_panics() {
        let (part, _) = booking(8);
        part.hand_back();
    }
}
