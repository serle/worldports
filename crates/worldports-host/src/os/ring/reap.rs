//! The ring's completions as its books see them: each posted entry read and released, its
//! operation ended, its slot and its entry settled; the ring's own cancels repeated while a
//! closing entry still has a watched operation; and the drop's drain.

use core::{ptr, time::Duration};
use std::{io, os::fd::AsFd, time::Instant};

use super::{
    LibcRing,
    ledger::{Ended, OpBook, Owner},
    sqe::{self, CQE_F_BUFFER, CQE_F_MORE, Cqe},
};
use crate::{Kernel, RingRegister, kernel::RawCall, linux::os as raw};

/// A completion the ring read: its operation's book when this was its final completion, the
/// kernel's answer and flags, and the slot a receive pool gave it.
#[derive(Clone, Copy, Debug)]
#[expect(dead_code, reason = "a program's completion reads them")]
pub(crate) struct Reaped {
    pub(crate) user_data: u64,
    pub(crate) res: i32,
    pub(crate) flags: u32,
    /// The operation, ended, when this completion is its last.
    pub(crate) ended: Option<OpBook>,
    /// The slot the kernel picked from a receive pool, done.
    pub(crate) picked: Option<u32>,
}

impl<K: Kernel> LibcRing<K> {
    /// Reads and releases the next completion the kernel posted, if any, and settles it in the
    /// books: the ring's own operations are finished here; the program's come back.
    #[expect(clippy::cast_ptr_alignment, reason = "the completion entries start 16-aligned (`Layout::of`) and each is 16 or 32 bytes")]
    pub(crate) fn reap(&mut self) -> Option<Reaped> {
        let at = self.cq.peek(self.cq_tail())? as usize;
        let entry = self.cqes.as_ptr().wrapping_add(at * self.cqe_size);
        // SAFETY: completion `at` is inside the completion entries (masked by the queue's size,
        // `Layout::of`), 16-aligned; the tail loaded with `Acquire` by `peek` passed it, so the
        // kernel wrote it before, and it is not written again until the head below passes it.
        let cqe = unsafe { ptr::read(entry.cast::<Cqe>()) };
        // SAFETY: as `sq_head`.
        self.cq.release(unsafe { self.words.cq_head.as_ref() });
        let user_data = cqe.user_data;
        let more = cqe.flags & CQE_F_MORE != 0;
        let group = self.ledger.op(user_data).and_then(|op| op.group);
        let picked = (cqe.flags & CQE_F_BUFFER != 0).then(|| u32::from((cqe.flags >> 16) as u16)).and_then(|bid| {
            let len = u32::try_from(cqe.res).unwrap_or(0);
            group.and_then(|g| self.ledger.picked(g, bid, len)).map(|()| bid)
        });
        let ended = if more {
            None
        } else {
            self.ledger.end(user_data).map(|(op, ended)| {
                if let (Some(i), Ended::EmptyNow) = (op.file, ended) {
                    self.entry_empty(i);
                }
                op
            })
        };
        let reaped = Reaped {
            user_data,
            res: cqe.res,
            flags: cqe.flags,
            ended,
            picked,
        };
        if let Some(op) = ended
            && !matches!(op.owner, Owner::Program(_))
        {
            self.settle_own(&op);
        }
        Some(reaped)
    }

    /// Empties entry `i`, which nothing names: the kernel's answer is checked, and a refusal
    /// keeps the entry closing, stuck, with its file.
    pub(crate) fn entry_empty(&mut self, i: u32) {
        let fd = self.regions.fd.as_fd();
        let emptied = self.regions.fd.kernel().io_uring_register(fd, RingRegister::File { at: i, fd: None }).is_ok();
        self.ledger.empty(i, emptied);
    }

    /// Finishes one of the ring's own operations: a cancel of a closing entry repeats while a
    /// watched operation naming it has not ended.
    fn settle_own(&mut self, op: &OpBook) {
        if op.owner == Owner::Recancel
            && let Some(i) = op.file
            && self.ledger.recancels(i)
            && !self.push_recancel(i)
        {
            self.ledger.owe_cancel(i, true);
        }
    }

    /// Pushes the cancels owed for want of room, while there is room.
    pub(crate) fn pay_owed_cancels(&mut self) {
        while let Some(i) = self.ledger.owed_cancel() {
            if !self.push_recancel(i) {
                return;
            }
            self.ledger.owe_cancel(i, false);
        }
    }

    /// Pushes the ring's own cancel of every operation naming entry `i`, unsubmitted; `false`
    /// when the submission queue has no room, or the books no room for one more operation.
    pub(crate) fn push_recancel(&mut self, i: u32) -> bool {
        if !self.ledger.room_for(1) || self.sq_vacant() == 0 {
            return false;
        }
        let mut op = OpBook::new(Owner::Recancel);
        op.file = Some(i);
        let user_data = self.ledger.begin(op);
        let pushed = self.fill(&sqe::cancel_fixed_file(i, user_data));
        debug_assert!(pushed, "room was checked");
        self.publish();
        true
    }

    /// Reaps every completion posted, handing each slot home: the drop's, whose completions no
    /// program reads.
    pub(crate) fn reap_all(&mut self) {
        while let Some(r) = self.reap() {
            let slot = r.picked.or_else(|| r.ended.filter(|op| matches!(op.owner, Owner::Program(_))).and_then(|op| op.slot));
            if let Some(i) = slot {
                let to = self.ledger.release(i);
                self.home(i, to);
            }
        }
        self.pay_owed_cancels();
    }

    /// Submits what is pushed and waits for one completion at most `within`, never past it:
    /// `Ok` once the kernel returned, the wait's `ETIME` and `EINTR` included.
    fn enter_within(&mut self, within: Duration) -> io::Result<()> {
        let timeout = libc::timespec {
            tv_sec: libc::time_t::try_from(within.as_secs()).unwrap_or(libc::time_t::MAX),
            tv_nsec: libc::c_long::from(within.subsec_nanos().cast_signed()),
        };
        match raw::io_uring_enter(self.regions.fd.as_fd(), self.sq_pending(), 1, Some(&timeout)) {
            Ok(_) => Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ETIME | libc::EINTR | libc::EBUSY)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The drop's drain: cancels everything in flight, then submits and reaps until nothing is,
    /// within `drop_within` on the machine's clock. Returns what is still in flight: 0, or the
    /// operations that may still write a slot, which keep the ring.
    pub(super) fn drained(&mut self) -> u32 {
        self.reap_all();
        if self.ledger.in_flight() == 0 {
            return 0;
        }
        if !self.regions.fd.kernel().admits_real(RawCall::IoUringEnter) {
            return self.ledger.in_flight();
        }
        let started = Instant::now();
        let mut cancelled = false;
        while self.ledger.in_flight() > 0 {
            if !cancelled && self.ledger.room_for(1) && self.sq_vacant() > 0 {
                let user_data = self.ledger.begin(OpBook::new(Owner::CancelAll));
                let pushed = self.fill(&sqe::cancel_all(user_data));
                debug_assert!(pushed, "room was checked");
                self.publish();
                cancelled = true;
            }
            let left = self.drop_within.saturating_sub(started.elapsed());
            if left.is_zero() || self.enter_within(left).is_err() {
                break;
            }
            self.reap_all();
        }
        self.ledger.in_flight()
    }
}
