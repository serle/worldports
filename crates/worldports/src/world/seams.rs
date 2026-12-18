//! The posting seams of the kernel's own families: one trait per raw call that hands a booked
//! range to the kernel or a device, each a [`Booked`] with the promise its call needs.
//!
//! A memory layer implements a seam for the part of a block it booked for that family; a poster
//! takes only parts of its own seam, so a part booked for one family cannot be posted to another.

use super::{Booked, FixedSlice};

/// A part of an `AF_XDP` UMEM, booked for one socket's fill or transmit ring.
///
/// The poster mints the part's [`Frame`](crate::Frame) with
/// [`Frame::from_booked`](crate::Frame::from_booked), posts the frame, and finds the part again
/// from the address of the frame the ring hands back.
///
/// # Safety
///
/// [`Booked`]'s contract, and: [`xdp_addr`](XdpBuffer::xdp_addr) is the first byte of one chunk
/// of the UMEM [`xdp_tag`](XdpBuffer::xdp_tag) names, which no other part stands for, taken out
/// of the UMEM's account with [`XdpUmem::take_unissued`](crate::XdpUmem::take_unissued) by the
/// layer that booked it (so the UMEM never issues it); and that
/// chunk stays mapped and booked (written by the kernel for a fill, read for a transmit) from
/// [`mark_posted`](Booked::mark_posted) until the socket's completion or receive ring hands the
/// frame back.
#[expect(unsafe_code, reason = "implementing a seam is a promise about the memory's lifetime")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not an AF_XDP part: lend it to the socket's token")]
pub unsafe trait XdpBuffer: Booked {
    /// Returns the address of the part's chunk: its byte offset from the start of the UMEM.
    fn xdp_addr(&self) -> u64;

    /// Returns the tag of the UMEM the part's chunk belongs to ([`XdpUmem::tag`](crate::XdpUmem::tag)).
    fn xdp_tag(&self) -> u16;
}

/// A fragment of a dma-buf bound to a socket's receive or transmit queues for devmem TCP.
///
/// # Safety
///
/// As [`XdpBuffer`], for the bound dma-buf: the fragment lies inside the binding it is posted
/// through, and stays booked until the socket's `SO_DEVMEM_DONTNEED` (receive) or its send's
/// completion (transmit) hands it back.
#[expect(unsafe_code, reason = "implementing a seam is a promise about the memory's lifetime")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not a devmem part: lend it to the socket's token")]
pub unsafe trait DevmemBuffer: Booked {}

/// A range of an `io_uring` zero-copy receive area, booked for one interface queue.
///
/// # Safety
///
/// As [`XdpBuffer`], for the area registered with the queue: the range lies inside it, and stays
/// booked until the program returns it to the queue's refill ring.
#[expect(unsafe_code, reason = "implementing a seam is a promise about the memory's lifetime")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not a zero-copy receive part: lend it to the queue's token")]
pub unsafe trait ZcrxBuffer: Booked {}

/// The range of a `MSG_ZEROCOPY` send.
///
/// # Safety
///
/// [`Booked`]'s contract, and: the range is not written from the send until the socket's error
/// queue reports the send's notification (`ZeroCopyDone`) covering it; the kernel reads the pages
/// until then.
#[expect(unsafe_code, reason = "implementing a seam is a promise about the memory's lifetime")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not a zero-copy send part: lend it to the socket's token")]
pub unsafe trait ZeroCopyBuffer: Booked {}

/// A range of a buffer registered in a ring's buffer table, for a fixed read or write
/// (`O_DIRECT` storage I/O included).
///
/// # Safety
///
/// [`Booked`]'s contract, and: [`slice`](DirectBuffer::slice) names a range of a buffer registered
/// on the ring the operation is pushed on, made from this part, and the part stays booked (written
/// by a read, read by a write) until the operation's completion is reaped.
#[expect(unsafe_code, reason = "implementing a seam is a promise about the memory's lifetime")]
#[diagnostic::on_unimplemented(message = "`{Self}` is not a registered-buffer part: reach the block through the ring's table and lend it to its token")]
pub unsafe trait DirectBuffer: Booked {
    /// Returns the registered range the part stands for.
    fn slice(&self) -> FixedSlice;
}

#[cfg(test)]
mod tests {
    #![expect(unsafe_code, reason = "test parts implementing each seam")]

    use super::{DevmemBuffer, DirectBuffer, XdpBuffer, ZcrxBuffer, ZeroCopyBuffer};
    use crate::{Booked, FixedSlice, RingIdentity, conformance::Booking};

    /// A test part: a booking, and the slice it stands for.
    #[derive(Debug)]
    struct Part {
        booking: Booking,
        slice: FixedSlice,
    }

    // SAFETY: the booking's own marks; the test hands the part to no device.
    unsafe impl Booked for Part {
        fn mark_posted(&mut self) {
            self.booking.mark_posted();
        }
        fn unpost(&mut self) {
            self.booking.unpost();
        }
    }
    // SAFETY: no device sees the part, and no UMEM has tag 0 in these tests.
    unsafe impl XdpBuffer for Part {
        fn xdp_addr(&self) -> u64 {
            0
        }
        fn xdp_tag(&self) -> u16 {
            0
        }
    }
    // SAFETY: as above.
    unsafe impl DevmemBuffer for Part {}
    // SAFETY: as above.
    unsafe impl ZcrxBuffer for Part {}
    // SAFETY: as above.
    unsafe impl ZeroCopyBuffer for Part {}
    // SAFETY: as above; the slice was made from the part's own booking.
    unsafe impl DirectBuffer for Part {
        fn slice(&self) -> FixedSlice {
            self.slice
        }
    }

    /// A poster that takes only a part of its own seam, and marks it around a refused call.
    fn post<P: DirectBuffer>(mut part: P, accepts: bool) -> Result<(FixedSlice, P), P> {
        part.mark_posted();
        if accepts {
            Ok((part.slice(), part))
        } else {
            part.unpost();
            Err(part)
        }
    }

    fn every_seam<P: XdpBuffer + DevmemBuffer + ZcrxBuffer + ZeroCopyBuffer + DirectBuffer>(_: &P) {}

    #[test]
    fn a_direct_part_is_posted_by_its_slice() {
        let ring = RingIdentity::new();
        let buffer = ring.buffer(16_384, 1, 0x20_0000, 8192);
        // SAFETY: the part goes to the test's poster, which hands nothing to a device.
        let (booking, ledger) = unsafe { Booking::new(4096) };
        let slice = buffer.slice(0..4096, None).expect("inside the range");
        let part = Part { booking, slice };
        every_seam(&part);
        let refused = post(part, false).expect_err("refused");
        assert!(!refused.booking.is_posted());
        let (posted, part) = post(refused, true).expect("accepted");
        assert_eq!(posted, slice);
        part.booking.hand_back();
        assert_eq!((ledger.posted(), ledger.unposted(), ledger.handed_back()), (2, 1, 1));
        let _ = ring.retire_buffer(buffer);
    }
}
