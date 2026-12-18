//! The ring's pushes, its submit and its wait: an operation or a linked chain checked whole and
//! then written into the submission queue, the queue handed to the kernel, and a wait for
//! completions bounded by a deadline on the world's clock.

use std::{io, os::fd::AsFd};

use super::{RingCore, calls::refused, prep::Prepared};
use crate::{
    Kernel,
    kernel::{RawCall, timespec},
    linux::os as raw,
    os::LibcOs,
};
use worldports::{Clock, HandBackError, RingIssuer, RingOp, Timestamp};

/// The refusal of a push the queue or the books have no room for.
#[cold]
#[inline(never)]
fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, "the submission queue is full: submit, then push again")
}

/// An `InvalidInput` naming why.
#[cold]
#[inline(never)]
fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

impl<K: Kernel> RingCore<K> {
    /// Whether `n` more operations fit both the submission queue and the books.
    #[inline]
    fn room(&self, n: u32) -> bool {
        self.sq_vacant() >= n && self.ledger.room_for(n as usize)
    }

    /// Takes the slot claim `op` carries home: once it is booked, the books hold the slot.
    #[inline]
    fn retire<I: RingIssuer>(&self, op: RingOp<'_, I>) {
        if let Some(slot) = op.into_slot() {
            let _ = self.identity.retire_slot(slot);
        }
    }

    /// Returns how many completions are posted and not yet read.
    #[inline]
    pub(crate) fn cq_ready(&self) -> u32 {
        self.cq.ready(self.cq_tail())
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// `ring_push`: checks `op` whole, then writes and publishes its entry.
    pub(in crate::os) fn ring_pushed<'f, I: RingIssuer>(&self, ring: &mut RingCore<K>, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
        if let Err(error) = ring.live() {
            return Err(HandBackError { error, value: op });
        }
        if !ring.room(1) {
            return Err(HandBackError { error: busy(), value: op });
        }
        let prepared = match ring.prepare(&op, |d| self.left(d)) {
            Ok(p) => p,
            Err(error) => return Err(HandBackError { error, value: op }),
        };
        ring.commit(prepared, false);
        ring.publish();
        ring.retire(op);
        Ok(())
    }

    /// `ring_push_or_submit`: pushes `op`, and when the queue is full submits once and pushes again.
    pub(in crate::os) fn ring_pushed_or_submitted<'f, I: RingIssuer>(&self, ring: &mut RingCore<K>, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
        match self.ring_pushed(ring, op) {
            Err(full) if full.error.kind() == io::ErrorKind::ResourceBusy => match self.ring_made_room(ring) {
                Ok(_) => self.ring_pushed(ring, full.value),
                Err(error) => Err(HandBackError { error, value: full.value }),
            },
            pushed => pushed,
        }
    }

    /// `ring_push_chain`: checks every operation, and that no slot is named twice and none is
    /// multishot, then writes and publishes all `N` entries linked, or none.
    pub(in crate::os) fn ring_chain_pushed<'f, I: RingIssuer, const N: usize>(&self, ring: &mut RingCore<K>, ops: [RingOp<'f, I>; N]) -> Result<(), HandBackError<[RingOp<'f, I>; N]>> {
        if let Err(error) = ring.live() {
            return Err(HandBackError { error, value: ops });
        }
        let n = u32::try_from(N).unwrap_or(u32::MAX);
        if n > ring.sq_entries() {
            return Err(HandBackError {
                error: invalid("a chain longer than the submission queue"),
                value: ops,
            });
        }
        if ops.iter().any(RingOp::multishot) {
            return Err(HandBackError {
                error: invalid("a chain holds no multishot operation"),
                value: ops,
            });
        }
        if !ring.room(n) {
            return Err(HandBackError { error: busy(), value: ops });
        }
        let mut slots = [(0, 0); N];
        let mut named = 0;
        for op in &ops {
            if let Some(slot) = op.slot() {
                match ring.identity.read_slot(slot) {
                    Ok(s) => slots[named] = s,
                    Err(error) => return Err(HandBackError { error, value: ops }),
                }
                named += 1;
            }
        }
        if let Err(why) = ring.ledger.check_chain(&slots[..named]) {
            return Err(HandBackError { error: refused(why), value: ops });
        }
        let mut prepared: [Option<Prepared>; N] = [const { None }; N];
        for (p, op) in prepared.iter_mut().zip(&ops) {
            match ring.prepare(op, |d| self.left(d)) {
                Ok(done) => *p = Some(done),
                Err(error) => return Err(HandBackError { error, value: ops }),
            }
        }
        for (k, p) in prepared.into_iter().enumerate() {
            let Some(p) = p else { unreachable!("every operation was prepared") };
            ring.commit(if k > 0 { p.linked() } else { p }, k + 1 < N);
        }
        ring.publish();
        for op in ops {
            ring.retire(op);
        }
        Ok(())
    }

    /// `ring_enter_by`: submits what is pushed, then waits until `wait_for` of the program's
    /// completions are posted or `deadline` passes on the world's clock, read again on every
    /// pass. The ring's own completions (its cancels of a closing entry) are reaped as they
    /// reach the head and never count.
    ///
    /// A submission thread takes the entries itself, so here it is only woken, once, if it
    /// sleeps. A polled ring's enter would spin in the kernel past the deadline, so it is asked
    /// for one look at the device a pass.
    pub(in crate::os) fn ring_entered_by(&self, ring: &mut RingCore<K>, wait_for: u32, deadline: Timestamp) -> io::Result<Option<u32>> {
        ring.live()?;
        self.admit_wait(RawCall::IoUringEnter)?;
        ring.pay_owed_cancels();
        // A parked cancel goes again once per waiting enter: a link the kernel issued after the
        // cancel missed it is reached even when nothing else is left to complete.
        ring.unpark_cancels();
        // A wait for more than the queue holds could never be met by what it shows.
        let want = wait_for.min(ring.cq_entries());
        let mut submitted = if ring.sq_poll { ring.sq_pending() } else { 0 };
        let mut woken = false;
        loop {
            // Read before the look, so `None` means a look made once the deadline had passed
            // found too few completions.
            let passed = self.passed(deadline);
            let (posted, mine) = ring.ready_for_program();
            let pending = if ring.sq_poll { 0 } else { ring.sq_pending() };
            let asleep = ring.sq_asleep();
            let due = pending > 0 || (asleep && !woken);
            let ready = mine >= want;
            if !due && ready {
                return Ok(Some(submitted));
            }
            if !due && passed {
                return Ok(None);
            }
            // The kernel counts every posted completion: wait for as many more as the program
            // still needs, beyond those already posted.
            let wait = if ready || ring.polls_itself() {
                0
            } else {
                posted.saturating_add(want - mine).min(ring.cq_entries())
            };
            woken |= asleep;
            match raw::io_uring_enter(ring.as_fd(), pending, wait, Some(&timespec(self.left(deadline))), raw::SqThread::woken(asleep)) {
                Ok(n) => submitted = submitted.saturating_add(n),
                // The kernel's timeout ended. Enough completions is the answer; otherwise the next
                // pass reads the clock, and waits again for the time left unless the deadline has
                // passed on it.
                Err(e) if e.raw_os_error() == Some(libc::ETIME) => {
                    if ring.ready_for_program().1 >= want {
                        return Ok(Some(submitted));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}
