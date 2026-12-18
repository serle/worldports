//! `LibcOs`'s completion driver: [`LibcRing`] over `io_uring`, its slots, pools and fixed-file
//! table, kept by a [`Ledger`](ledger::Ledger) the loom models and Miri run.
//!
//! The ring maps both queues, its slots and each receive pool's buffer ring itself, and registers
//! the slots and the buffer rings with the kernel, so the kernel reads and writes the same pages
//! for the ring's whole life and the ring decides when that ends: its drop unmaps only once no
//! operation that could write a slot is in flight.

mod buffers;
mod calls;
mod close;
mod layout;
mod ledger;
#[cfg(all(test, worldports_loom))]
mod loom_models;
mod made;
mod next;
mod os_impl;
mod polled;
mod prep;
mod push;
mod queue;
mod reap;
mod sqe;
mod zcrx;

use core::{
    fmt,
    marker::PhantomData,
    mem::ManuallyDrop,
    ptr::{self, NonNull},
    sync::atomic::{AtomicU16, AtomicU32, Ordering},
    time::Duration,
};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    thread::{self, ThreadId},
    vec::Vec,
};

use self::buffers::Buffers;
use self::ledger::{Ledger, Return};
pub(super) use self::made::Made;
pub use self::next::LibcCompletion;
pub(super) use self::os_impl::ring_impl;
use self::queue::{Consumer, Producer};
use self::sqe::{self as sqe_, Sqe};
use super::{LibcFd, LibcMapping};
use crate::{HostForkGuard, Kernel, Leaked, Linux, kernel::released, linux::os::NvmePassthru};
use worldports::{AnyThread, ForkGuard, Forked, Leak, OtherIssuer, RecvMeta, RingIdentity, RingIssuer};

/// A completion ring [`LibcOs`](super::LibcOs) made, of issuer `I`: an `io_uring` descriptor,
/// the mappings of its queues, its slots and its buffer rings, its books, and the fork guard of
/// the process that made it.
///
/// In a forked child each call on it answers `Forked`, and its drop does nothing: its queues are
/// the parent's. A [`SingleIssuer`](worldports::SingleIssuer) ring stays on the thread that made
/// it, and refuses a call from any other ([`OtherIssuer`]).
pub struct LibcRing<K: Kernel = Linux, I: RingIssuer = AnyThread> {
    pub(super) core: RingCore<K>,
    issuer: PhantomData<I>,
}

impl<K: Kernel, I: RingIssuer> LibcRing<K, I> {
    /// The ring of `core`.
    pub(super) const fn of(core: RingCore<K>) -> Self {
        Self { core, issuer: PhantomData }
    }
}

impl<K: Kernel, I: RingIssuer> fmt::Debug for LibcRing<K, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.core.fmt(f)
    }
}

/// The ring's descriptor, for a request the world has no call for. Two uses fall outside the
/// ring's books, and the program keeps out of both: another ring posting into this one
/// (`IORING_OP_MSG_RING`), whose completion would read as one of this ring's operations or, with
/// bit 31 of its low word set, as a registration's tag; and an edit of the buffer table behind the
/// ring (`Kernel::io_uring_register` with `RingRegister::EmptyBuffer`), which leaves the entry
/// counted as unpinning for good.
impl<K: Kernel, I: RingIssuer> AsFd for LibcRing<K, I> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.core.as_fd()
    }
}

impl<K: Kernel, I: RingIssuer> Leak for LibcRing<K, I> {
    /// As the ring's own: tells the kernel the ring is kept, then forgets it.
    #[track_caller]
    fn leak(self) {
        self.core.leak();
    }
}

/// The ring itself, which [`LibcRing`] wraps with its issuer.
pub(super) struct RingCore<K: Kernel> {
    sq: Producer,
    cq: Consumer,
    words: Words,
    sqes: NonNull<u8>,
    sqe_size: usize,
    cqes: NonNull<u8>,
    cqe_size: usize,
    /// Each operation index's run of memory the kernel reads after the push, and writes for a
    /// message receive (`prep::SCRATCH`).
    scratch: NonNull<u8>,
    slot_len: u32,
    /// Each slot's address, by index.
    slot_at: Vec<NonNull<u8>>,
    /// Each receive pool's buffer ring, by group.
    pools: Vec<BufRing>,
    /// Each zero-copy receive queue registered, by index.
    zcrx: Vec<zcrx::ZcrxRing>,
    ledger: Ledger,
    /// The caller's registered ranges, and the slice of each fixed operation in flight.
    buffers: Buffers,
    pub(super) identity: RingIdentity,
    /// What arrived beside the bytes of the last message receive reaped.
    received: RecvMeta,
    drop_within: Duration,
    big: bool,
    /// Whether a kernel thread takes the submissions (`IORING_SETUP_SQPOLL`).
    sq_poll: bool,
    /// Whether completions are polled from the device (`IORING_SETUP_IOPOLL`).
    io_poll: bool,
    /// While the ring's own cancel of everything in flight is out, the submission queue's tail
    /// past it: an operation pushed after it is not cancelled by it.
    cancelled_to: Option<u32>,
    guard: HostForkGuard,
    /// The thread that made a single-issuer ring, the only one that may enter it; `None` for a
    /// ring any thread enters.
    issuer: Option<ThreadId>,
    regions: ManuallyDrop<Regions<K>>,
}

/// The words of the queues' mapping the ring reads or writes.
#[derive(Clone, Copy, Debug)]
struct Words {
    sq_head: NonNull<AtomicU32>,
    sq_tail: NonNull<AtomicU32>,
    sq_flags: NonNull<AtomicU32>,
    cq_head: NonNull<AtomicU32>,
    cq_tail: NonNull<AtomicU32>,
}

/// A receive pool's buffer ring: the entries the ring publishes, which the kernel picks from.
#[derive(Debug)]
struct BufRing {
    producer: Producer,
    entries: NonNull<u8>,
}

/// What the ring releases when it drops: its descriptor first, then its mappings.
struct Regions<K: Kernel> {
    fd: LibcFd<K>,
    #[expect(dead_code, reason = "held to be unmapped at the drop, after the descriptor closes")]
    rings: LibcMapping<K>,
    #[expect(dead_code, reason = "held to be unmapped at the drop, after the descriptor closes")]
    sqes: LibcMapping<K>,
    #[expect(dead_code, reason = "held to be unmapped at the drop: the kernel reads it for operations in flight")]
    scratch: LibcMapping<K>,
    slots: Vec<LibcMapping<K>>,
    buf_rings: Vec<LibcMapping<K>>,
    /// Each zero-copy receive queue's refill ring, which the kernel reads until the descriptor
    /// closes.
    zcrx_rings: Vec<LibcMapping<K>>,
}

// SAFETY: the ring's pointers are into mappings it owns (`regions`), which move with it; moving it
// to another thread moves the right to use and release them. A shared ring's kernel does not care
// which thread enters it; a single-issuer ring checks the calling thread itself (`live`) before
// every call that could enter it, and its drop enters only on its maker. `K` is `Send`.
unsafe impl<K: Kernel> Send for RingCore<K> {}
// SAFETY: every call that reads or writes the shared mappings takes `&mut RingCore`; a shared
// reference reads only the books and the identity, which are plain values, and the descriptor.
unsafe impl<K: Kernel> Sync for RingCore<K> {}

impl<K: Kernel> fmt::Debug for RingCore<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibcRing({}, {:?})", self.regions.fd.as_fd().as_raw_fd(), self.ledger)
    }
}

/// The ring's descriptor.
impl<K: Kernel> AsFd for RingCore<K> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.regions.fd.as_fd()
    }
}

/// The size of a buffer ring's entry, `struct io_uring_buf`.
const BUF_SIZE: usize = 16;
/// `IORING_SQ_CQ_OVERFLOW`, in the submission queue's flags.
const SQ_CQ_OVERFLOW: u32 = 1 << 1;

thread_local! {
    /// This thread's id, read once: `thread::current()` clones the thread's handle (an `Arc`) on
    /// every call, which a single-issuer ring's check would pay on every push and reap (D70).
    static THIS_THREAD: ThreadId = thread::current().id();
}

/// The calling thread's id, from its thread-local copy; in a thread-local's destructor that runs
/// after the copy is gone, from `thread::current()`.
#[inline]
pub(super) fn this_thread() -> ThreadId {
    THIS_THREAD.try_with(|id| *id).unwrap_or_else(|_| thread::current().id())
}

impl<K: Kernel> RingCore<K> {
    /// `Ok`; `Forked` in a forked child; [`OtherIssuer`] on a thread that may not enter a
    /// single-issuer ring.
    #[inline]
    fn live(&self) -> io::Result<()> {
        if self.guard.is_forked() {
            return Err(io::Error::other(Forked));
        }
        if !self.on_issuer() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, OtherIssuer));
        }
        Ok(())
    }

    /// Whether the calling thread may enter the ring: any thread for a shared ring, the maker for
    /// a single-issuer one.
    #[inline]
    fn on_issuer(&self) -> bool {
        self.issuer.is_none_or(|t| t == this_thread())
    }

    /// The submission queue's head, which the kernel stores.
    #[inline]
    fn sq_head(&self) -> &AtomicU32 {
        // SAFETY: a word of the queues' mapping, which `regions` keeps mapped while the ring
        // lives, 4-aligned and inside it (`Layout::of`, from `Kernel`'s *Ring geometry*); the
        // kernel accesses it only atomically.
        unsafe { self.words.sq_head.as_ref() }
    }

    /// The completion queue's tail, which the kernel stores.
    #[inline]
    fn cq_tail(&self) -> &AtomicU32 {
        // SAFETY: as `sq_head`.
        unsafe { self.words.cq_tail.as_ref() }
    }

    /// Returns how many submission entries are free.
    #[inline]
    fn sq_vacant(&self) -> u32 {
        self.sq.vacant(self.sq_head())
    }

    /// Returns how many published entries the kernel has not yet taken: every push publishes.
    #[inline]
    fn sq_pending(&self) -> u32 {
        self.sq.pending(self.sq_head())
    }

    /// The submission queue's flags, which the kernel stores.
    #[inline]
    fn sq_flags(&self) -> &AtomicU32 {
        // SAFETY: as `sq_head`.
        unsafe { self.words.sq_flags.as_ref() }
    }

    /// Whether the ring's submission thread sleeps with entries left to take, so an enter must
    /// wake it: never on a ring without one.
    #[inline]
    fn sq_asleep(&self) -> bool {
        self.sq_poll && self.sq.asleep(self.sq_flags()) && self.sq_pending() > 0
    }

    /// Returns the completion queue's entries.
    #[inline]
    fn cq_entries(&self) -> u32 {
        self.cq.entries()
    }

    /// Whether the kernel holds completions the completion queue had no room for
    /// (`IORING_SQ_CQ_OVERFLOW`): an enter moves them in.
    #[inline]
    fn cq_overflowed(&self) -> bool {
        // Relaxed: the flag only says an enter is due; the completions it moves are read through
        // the tail, with `Acquire`.
        self.sq_flags().load(Ordering::Relaxed) & SQ_CQ_OVERFLOW != 0
    }

    /// Returns the submission queue's entries.
    #[inline]
    fn sq_entries(&self) -> u32 {
        self.sq.entries()
    }

    /// Writes `sqe` into the next free submission entry, unpublished; `false` when none is free.
    #[inline]
    #[expect(clippy::cast_ptr_alignment, reason = "the entries' mapping is page-aligned and each entry 64 or 128 bytes")]
    fn fill(&mut self, sqe: &Sqe, cmd: Option<&NvmePassthru>) -> bool {
        if self.sq_vacant() == 0 {
            return false;
        }
        let at = self.sq.next() as usize;
        let entry = self.sqes.as_ptr().wrapping_add(at * self.sqe_size);
        // SAFETY: entry `at` is inside the entries' mapping (`at` is masked by the queue's size,
        // and the mapping holds that many entries of `sqe_size`: `Layout::of`), 64-aligned, and
        // the ring's alone to write: the kernel's head, loaded with `Acquire` by `sq_vacant`, has
        // passed it, so the kernel has read it and will not again until it is published.
        unsafe { ptr::write(entry.cast::<Sqe>(), *sqe) };
        if self.big {
            // SAFETY: the entry's second 64 bytes, inside its 128 (big entries), the ring's as
            // above.
            unsafe { ptr::write_bytes(entry.wrapping_add(size_of::<Sqe>()), 0, size_of::<Sqe>()) };
            if let Some(cmd) = cmd {
                // SAFETY: the command's 72 bytes from offset 48 end at 120, inside the entry's
                // 128, the ring's as above; offset 48 of a 64-aligned entry is 8-aligned.
                unsafe { ptr::write(entry.wrapping_add(sqe_::CMD_AT).cast::<NvmePassthru>(), *cmd) };
            }
        }
        debug_assert!(self.big || cmd.is_none(), "an NVMe command needs a 128-byte entry");
        true
    }

    /// Publishes the entries filled since the last publish: the kernel takes them at the next
    /// enter, or at any moment from here on a ring with a submission thread.
    #[inline]
    fn publish(&mut self) {
        // SAFETY: as `sq_tail`, a word of the queues' mapping, kept mapped by `regions`.
        let tail = unsafe { self.words.sq_tail.as_ref() };
        self.sq.publish(tail);
    }

    /// Returns slot `i`'s bytes.
    ///
    /// # Safety
    ///
    /// Slot `i` is lent or done (the ledger says so): no operation in flight names it and no
    /// receive pool holds it, so the kernel does not write it while the borrow of the ring lives.
    #[inline]
    unsafe fn slot_mut(&mut self, i: u32) -> &mut [u8] {
        let at = self.slot_at[i as usize];
        // SAFETY: `slot_len` bytes at `at` are one slot of a mapping `regions` keeps mapped while
        // the ring lives; nothing else reads or writes them (this function's contract), and the
        // borrow is the ring's.
        unsafe { core::slice::from_raw_parts_mut(at.as_ptr(), self.slot_len as usize) }
    }

    /// Returns slot `i` to the pool the books send it to, publishing it to a receive pool's
    /// buffer ring there.
    fn home(&mut self, i: u32, to: Return) {
        if let Return::Pool(g) = to {
            self.publish_to_pool(g, i);
        }
    }

    /// Publishes slot `i` to receive pool `g`'s buffer ring: one entry, then its tail.
    #[expect(clippy::cast_ptr_alignment, reason = "a buffer ring is page-aligned and its entries 16 bytes, so each field is aligned")]
    fn publish_to_pool(&mut self, g: u16, i: u32) {
        let addr = self.slot_at[i as usize].as_ptr().addr() as u64;
        let slot_len = self.slot_len;
        let pool = &mut self.pools[usize::from(g)];
        let at = pool.producer.next() as usize;
        let entry = pool.entries.as_ptr().wrapping_add(at * BUF_SIZE);
        #[expect(clippy::cast_possible_truncation, reason = "a slot's index is below 2^14 (`MAX_SLOTS`)")]
        let bid = i as u16;
        // SAFETY: entry `at` is inside the buffer ring's mapping (masked by its size, a power of
        // two at least its pool's target, which the books never exceed), 8-aligned; the kernel
        // reads it only after the tail below passes it, and the books hold at most `target`
        // entries unconsumed, so this one was consumed. The writes skip the entry's last two
        // bytes, which are the ring's tail when `at` is 0.
        unsafe { ptr::write(entry.cast::<u64>(), addr) };
        // SAFETY: the same entry's `len`, 4-aligned at 8.
        unsafe { ptr::write(entry.wrapping_add(8).cast::<u32>(), slot_len) };
        // SAFETY: the same entry's `bid`, 2-aligned at 12.
        unsafe { ptr::write(entry.wrapping_add(12).cast::<u16>(), bid) };
        let tail = pool.entries.as_ptr().wrapping_add(14).cast::<AtomicU16>();
        // SAFETY: the tail overlays the first entry's last two bytes (`struct io_uring_buf_ring`),
        // 2-aligned, inside the mapping; the kernel only loads it.
        pool.producer.publish16(unsafe { &*tail });
    }

    /// Takes everything out of the ring without releasing it, and tells the kernel the ring is
    /// kept: its descriptor stays open and its mappings mapped.
    #[track_caller]
    fn keep(&mut self, in_flight: u32) {
        // SAFETY: `regions` is taken once, here or in `drop`, and never read after.
        let regions = unsafe { ManuallyDrop::take(&mut self.regions) };
        regions.fd.kernel().leak(Leaked::Ring { fd: regions.fd.as_fd(), in_flight });
        core::mem::forget(regions);
    }
}

impl<K: Kernel> Leak for RingCore<K> {
    /// Tells the kernel the ring is kept ([`Kernel::leak`]), then forgets it: its descriptor
    /// open, its mappings mapped, its operations running.
    #[track_caller]
    fn leak(self) {
        let mut this = ManuallyDrop::new(self);
        let in_flight = this.ledger.in_flight();
        this.keep(in_flight);
    }
}

impl<K: Kernel> Drop for RingCore<K> {
    /// Waits for the kernel to finish with every slot (cancelling what is in flight, within
    /// `drop_within`), then closes the ring and unmaps; past the bound, keeps the ring whole and
    /// reports it through [`Kernel::leak`]. In a forked child it does nothing.
    fn drop(&mut self) {
        if self.guard.is_forked() {
            // SAFETY: `regions` is taken once and never read after.
            core::mem::forget(unsafe { ManuallyDrop::take(&mut self.regions) });
            return;
        }
        let kernel = self.regions.fd.kernel().clone();
        let number = self.regions.fd.as_fd().as_raw_fd();
        if !self.on_issuer() {
            // Another thread may not enter the ring to wait for it: with nothing in flight it is
            // released at once, else kept whole.
            let in_flight = self.ledger.in_flight();
            if in_flight == 0 {
                // SAFETY: `regions` is taken once and never read after; nothing in flight can
                // write a slot or read a buffer ring.
                drop(unsafe { ManuallyDrop::take(&mut self.regions) });
            } else {
                self.keep(in_flight);
            }
            return;
        }
        released(&kernel, "LibcRing::drop", true, &|f| write!(f, "{number}"), || {
            let in_flight = self.drained();
            if in_flight == 0 {
                // SAFETY: `regions` is taken once and never read after; nothing in flight can
                // write a slot or read a buffer ring.
                drop(unsafe { ManuallyDrop::take(&mut self.regions) });
            } else {
                self.keep(in_flight);
            }
            Ok(())
        });
    }
}
