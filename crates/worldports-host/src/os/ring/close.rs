//! The ring closed by a call: its operations cancelled and waited for, so that its drop, which
//! follows, has nothing to wait for.

use core::time::Duration;
use std::io;

use super::{LibcRing, RingCore};
use crate::{Kernel, kernel::RawCall, os::LibcOs};
use worldports::{Clock, HandBackError, RingIssuer, Timestamp};

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// `ring_close`, and `ring_close_by` with a `deadline`: the ring comes back while an operation
    /// is in flight.
    #[expect(clippy::result_large_err, reason = "the refusal is the ring itself, by value; a close is never hot")]
    pub(in crate::os) fn ring_closed<I: RingIssuer>(&self, mut ring: LibcRing<K, I>, deadline: Option<Timestamp>) -> Result<(), HandBackError<LibcRing<K, I>>> {
        match self.ring_emptied(&mut ring.core, deadline) {
            Ok(()) => {
                // Nothing is in flight: the drop releases the ring at once.
                drop(ring);
                Ok(())
            }
            Err(error) => Err(HandBackError { error, value: ring }),
        }
    }

    /// Reaps what is posted, cancels what is in flight, and enters until nothing is: once without
    /// a `deadline`, and until it with one.
    fn ring_emptied(&self, ring: &mut RingCore<K>, deadline: Option<Timestamp>) -> io::Result<()> {
        ring.live()?;
        ring.reap_all();
        if ring.ledger.in_flight() == 0 {
            return Ok(());
        }
        self.admit_wait(RawCall::IoUringEnter)?;
        // A polled ring runs no cancel: its operations are a drive's, which end by themselves.
        let mut cancelled = ring.io_poll;
        loop {
            cancelled = cancelled || ring.push_cancel_all();
            // Read before the look, so a refusal means a look made once the deadline had passed.
            let left = deadline.map_or(Duration::ZERO, |d| self.left(d));
            ring.enter_within(left)?;
            ring.reap_all();
            if ring.ledger.in_flight() == 0 {
                return Ok(());
            }
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::ResourceBusy, "the ring has operations in flight: their cancel is asked for"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use crate::Host;
    use worldports::{EventfdFlags, Interest, Os as _, RingConfig, RingOp, Token, World as _};

    /// A close whose enter failed hands the ring back with its cancel pushed, and the program may
    /// push again: the drop must cancel that operation too, or it keeps the ring.
    #[test]
    #[cfg_attr(miri, ignore = "real system calls")]
    fn an_operation_pushed_after_the_cancel_is_cancelled_by_the_drop() {
        let os = Host.os();
        let quiet = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
        let config = RingConfig {
            drop_within: Duration::from_millis(500),
            ..RingConfig::default()
        };
        let mut ring = os.ring_setup(config).expect("ring_setup");
        let file = os.ring_register(&mut ring, &quiet).expect("ring_register");
        os.ring_push(&mut ring, RingOp::poll_add(&file, Interest::READABLE, Token(1))).expect("the first poll");
        assert!(ring.core.push_cancel_all(), "room for the cancel");
        os.ring_push(&mut ring, RingOp::poll_add(&file, Interest::READABLE, Token(2))).expect("the second poll");
        assert_eq!(ring.core.drained(), 0, "operations still in flight");
        os.ring_unregister(&mut ring, file).expect("ring_unregister");
    }
}
