//! The ring's completions as its books see them: each posted entry read and released, its
//! operation ended, its slot and its entry settled; the ring's own cancels repeated while a
//! closing entry still has a watched operation; and the drop's drain.

use core::{ptr, time::Duration};
use std::{io, os::fd::AsFd, time::Instant};

use super::{
    RingCore,
    buffers::FixedOut,
    ledger::{Ended, OpBook, Owner, Tag},
    sqe::{self, CQE_F_BUFFER, CQE_F_MORE, Cqe},
};
use crate::{
    Kernel, RingRegister,
    kernel::RawCall,
    linux::{net::MsgRoom, os as raw},
};

/// A completion the ring read: its operation's book, whether this was its final completion,
/// the kernel's answer and flags, the slot a receive pool gave it, and a big completion's first
/// extra word.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reaped {
    /// The operation, as the books held it; `None` for a `user_data` the books do not know.
    pub(crate) book: Option<OpBook>,
    /// This was the operation's final completion: it is ended in the books.
    pub(crate) last: bool,
    pub(crate) res: i32,
    pub(crate) flags: u32,
    /// The slot the kernel picked from a receive pool, done.
    pub(crate) picked: Option<u32>,
    /// A 32-byte completion's first extra word (an NVMe command's result), else 0.
    pub(crate) extra: u64,
    /// A fixed read's or write's slice, counted out at its final completion.
    pub(crate) fixed: Option<FixedOut>,
}

impl<K: Kernel> RingCore<K> {
    /// Returns the `user_data` of the posted completion `n` past the next one to read: `None`
    /// when no more than `n` are posted.
    #[expect(clippy::cast_ptr_alignment, reason = "the completion entries start 16-aligned (`Layout::of`) and each is 16 or 32 bytes")]
    fn posted_user_data(&self, n: u32) -> Option<u64> {
        if self.cq_ready() <= n {
            return None;
        }
        let at = self.cq.after(n) as usize;
        let entry = self.cqes.as_ptr().wrapping_add(at * self.cqe_size);
        // SAFETY: completion `at` is inside the completion entries (masked by the queue's size,
        // `Layout::of`), 16-aligned, and posted: `cq_ready`, whose tail was loaded with `Acquire`,
        // passed it, and the kernel does not write it again until the head passes it.
        Some(unsafe { ptr::read(entry.cast::<Cqe>()) }.user_data)
    }

    /// Whether the posted completion `n` past the next one is an operation of the program's.
    fn programs(&self, n: u32) -> bool {
        self.posted_user_data(n)
            .and_then(|user_data| self.ledger.op(user_data))
            .is_some_and(|op| matches!(op.owner, Owner::Program(_)))
    }

    /// Reaps the ring's own completions at the head of the completion queue, then answers how
    /// many completions are posted and how many of them are the program's: a wait counts only
    /// those, so the ring's own cancels never end it.
    pub(crate) fn ready_for_program(&mut self) -> (u32, u32) {
        // The ring's own completions are cancels of a closing entry, which counts them, and the
        // tags of emptied caller entries: with no entry closing or unpinning, every posted
        // completion is the program's.
        if self.ledger.counts().1 == 0 && self.buffers.unpinning() == 0 {
            let posted = self.cq_ready();
            return (posted, posted);
        }
        while self.cq_ready() > 0 && !self.programs(0) {
            let _ = self.reap();
        }
        let posted = self.cq_ready();
        let mine = (0..posted).filter(|&n| self.programs(n)).count();
        (posted, u32::try_from(mine).unwrap_or(u32::MAX))
    }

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
        let extra = if self.cqe_size > size_of::<Cqe>() {
            // SAFETY: a 32-byte completion's next 8 bytes, inside the same entry and 8-aligned,
            // written by the kernel before the tail `peek` loaded.
            unsafe { ptr::read(entry.wrapping_add(size_of::<Cqe>()).cast::<u64>()) }
        } else {
            0
        };
        // SAFETY: as `sq_head`.
        self.cq.release(unsafe { self.words.cq_head.as_ref() });
        let user_data = cqe.user_data;
        if self.buffers.unpinned(user_data) {
            return Some(Reaped {
                book: None,
                last: true,
                res: cqe.res,
                flags: cqe.flags,
                picked: None,
                extra,
                fixed: None,
            });
        }
        let more = cqe.flags & CQE_F_MORE != 0;
        let book = self.ledger.op(user_data).copied();
        let group = book.and_then(|op| op.group);
        let picked = (cqe.flags & CQE_F_BUFFER != 0).then(|| u32::from((cqe.flags >> 16) as u16)).and_then(|bid| {
            let len = u32::try_from(cqe.res).unwrap_or(0);
            group.and_then(|g| self.ledger.picked(g, bid, len, self.slot_len)).map(|()| bid)
        });
        if let Some(op) = book
            && op.tag == Tag::RecvMsg
            && !more
            && let Ok(len) = usize::try_from(cqe.res)
        {
            #[expect(clippy::cast_possible_truncation, reason = "the low 32 bits are the operation's index")]
            // SAFETY: the books know `user_data`, so its low 32 bits are an operation index.
            let room = unsafe { self.room_at(user_data as u32 as usize) };
            // SAFETY: the books know `user_data`, a message receive whose push made its room in
            // its index's scratch run (`put_recv`); this is its final completion, after which
            // the kernel writes the room no more (`Kernel`'s *Ring completions*), and the index
            // is not reused before this returns.
            self.received = unsafe { MsgRoom::received(room, len) };
        }
        // Any completion but the ring's own cancel of an entry is progress: a parked cancel may
        // now be pushed again. A cancel repeated on its own completion alone would keep the
        // ring busy while nothing else moves.
        let progress = book.is_some_and(|op| op.owner != Owner::Recancel);
        if progress {
            self.ledger.progressed();
        }
        #[expect(clippy::cast_possible_truncation, reason = "the low 32 bits are the operation's index")]
        let fixed = if more || book.is_none() { None } else { self.buffers.ended(user_data as u32 as usize) };
        let last = !more
            && self.ledger.end(user_data).is_some_and(|(op, ended)| {
                if let (Some(i), Ended::EmptyNow) = (op.file, ended) {
                    self.entry_empty(i);
                }
                true
            });
        if let Some(op) = book
            && last
            && !matches!(op.owner, Owner::Program(_))
        {
            self.settle_own(&op);
        }
        if progress {
            self.unpark_cancels();
        }
        Some(Reaped {
            book,
            last,
            res: cqe.res,
            flags: cqe.flags,
            picked,
            extra,
            fixed,
        })
    }

    /// Empties entry `i`, which nothing names: the kernel's answer is checked, and a refusal
    /// keeps the entry closing, stuck, with its file.
    pub(crate) fn entry_empty(&mut self, i: u32) {
        let fd = self.regions.fd.as_fd();
        let emptied = self.regions.fd.kernel().io_uring_register(fd, RingRegister::File { at: i, fd: None }).is_ok();
        self.ledger.empty(i, emptied);
    }

    /// Finishes one of the ring's own operations: a cancel of a closing entry repeats while a
    /// watched operation naming it has not ended, at once if another completion was reaped
    /// since it was pushed, else (parked) once one is or the program enters to wait.
    fn settle_own(&mut self, op: &OpBook) {
        if op.owner == Owner::CancelAll {
            self.cancelled_to = None;
        }
        if op.owner == Owner::Recancel
            && let Some(i) = op.file
            && self.ledger.recancels(i)
        {
            if !self.ledger.progressed_since_cancel(i) {
                self.ledger.park(i);
            } else if !self.push_recancel(i) {
                self.ledger.owe_cancel(i, true);
            }
        }
    }

    /// Pushes again each parked cancel whose entry still has a watched operation not ended,
    /// owing it when there is no room; a parked cancel with nothing left to watch is dropped.
    pub(crate) fn unpark_cancels(&mut self) {
        while let Some(i) = self.ledger.unpark() {
            if self.ledger.recancels(i) && !self.push_recancel(i) {
                self.ledger.owe_cancel(i, true);
            }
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
        debug_assert!(!self.ledger.cancelling(i), "one re-cancel per entry is in flight at a time");
        let mut op = OpBook::new(Owner::Recancel);
        op.file = Some(i);
        let user_data = self.ledger.begin(op);
        let pushed = self.fill(&sqe::cancel_fixed_file(i, user_data), None);
        debug_assert!(pushed, "room was checked");
        self.publish();
        true
    }

    /// Reaps every completion posted, handing each slot home: the drop's, whose completions no
    /// program reads.
    pub(crate) fn reap_all(&mut self) {
        while let Some(r) = self.reap() {
            let slot = r.picked.or_else(|| r.book.filter(|op| r.last && matches!(op.owner, Owner::Program(_))).and_then(|op| op.slot));
            if let Some(i) = slot {
                let to = self.ledger.release(i);
                self.home(i, to);
            }
        }
        self.pay_owed_cancels();
    }

    /// Submits what is pushed and waits for one completion at most `within`, never past it:
    /// `Ok` once the kernel returned, the wait's `ETIME` and `EINTR` included.
    pub(super) fn enter_within(&mut self, within: Duration) -> io::Result<()> {
        let timeout = libc::timespec {
            tv_sec: libc::time_t::try_from(within.as_secs()).unwrap_or(libc::time_t::MAX),
            tv_nsec: libc::c_long::from(within.subsec_nanos().cast_signed()),
        };
        // A polled ring's enter would spin in the kernel with no timeout: one look at the device.
        let wait = u32::from(!self.polls_itself());
        match raw::io_uring_enter(self.regions.fd.as_fd(), self.sq_pending(), wait, Some(&timeout), raw::SqThread::woken(self.sq_asleep())) {
            Ok(_) => Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ETIME | libc::EINTR | libc::EBUSY)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Pushes the ring's own cancel of everything in flight, unsubmitted, unless one is already
    /// out with nothing pushed after it; `false` when the submission queue or the books have no
    /// room for it.
    pub(super) fn push_cancel_all(&mut self) -> bool {
        if self.cancelled_to == Some(self.sq.filled()) {
            return true;
        }
        if !self.ledger.room_for(1) || self.sq_vacant() == 0 {
            return false;
        }
        let user_data = self.ledger.begin(OpBook::new(Owner::CancelAll));
        let pushed = self.fill(&sqe::cancel_all(user_data), None);
        debug_assert!(pushed, "room was checked");
        self.publish();
        self.cancelled_to = Some(self.sq.filled());
        true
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
        // A polled ring runs no cancel: its operations are a drive's, which end by themselves.
        let mut cancelled = self.io_poll;
        while self.ledger.in_flight() > 0 {
            cancelled = cancelled || self.push_cancel_all();
            let left = self.drop_within.saturating_sub(started.elapsed());
            if left.is_zero() || self.enter_within(left).is_err() {
                break;
            }
            self.reap_all();
        }
        self.ledger.in_flight()
    }
}
