//! loom models of the ring: its own [`Producer`], [`Consumer`] and [`Ledger`] against a modelled
//! kernel thread, the queue entries and the slots' bytes in loom cells, so a read the orderings do
//! not order after its write is a race loom reports. Run with
//! `RUSTFLAGS="--cfg worldports_loom" cargo test -p worldports-host --lib os::ring::loom_models`.
//!
//! The properties:
//! - **`OneHolder`**: a slot's bytes are written by one side at a time: the program while it
//!   is lent or done, the kernel while its operation is in flight or its pool holds it.
//! - **`KernelUnreachable`**: once an operation's final completion is reaped, the kernel never
//!   writes its slot again.
//! - **`NoWriteAfterUnmap`**: the drop unmaps (writes, here) the slots only once nothing is in
//!   flight.
//! - **`CountExact`**: an entry's count is the operations naming it not yet ended.
//! - **`ClosingEmpties`**: a closing entry empties once, at its last operation's end.
//! - **`NoLostWake`**: a submission thread that sleeps on an entry is woken for it.

use core::sync::atomic::Ordering;

use loom::{
    cell::UnsafeCell,
    hint,
    sync::{
        Arc,
        atomic::{AtomicU16, AtomicU32, fence},
    },
    thread,
};

use super::{
    ledger::{Ended, Ledger, OpBook, Owner, Unregistered},
    queue::{Consumer, Producer, SQ_NEED_WAKEUP, Shared},
};

impl Shared<u32> for AtomicU32 {
    fn load(&self, order: Ordering) -> u32 {
        Self::load(self, order)
    }
    fn store(&self, v: u32, order: Ordering) {
        Self::store(self, v, order);
    }
}

impl Shared<u16> for AtomicU16 {
    fn load(&self, order: Ordering) -> u16 {
        Self::load(self, order)
    }
    fn store(&self, v: u16, order: Ordering) {
        Self::store(self, v, order);
    }
}

/// Runs `f` under loom with at most three preemptions: each side spins on the other's word, and
/// an unbounded search of the spins never ends.
fn model(f: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(f);
}

/// Two entries per queue: enough to wrap.
const ENTRIES: u32 = 2;

/// The memory the program shares with the modelled kernel: each queue's words and entries, and
/// the slots' bytes.
struct Memory {
    sq_head: AtomicU32,
    sq_tail: AtomicU32,
    sqes: [UnsafeCell<u64>; ENTRIES as usize],
    cq_head: AtomicU32,
    cq_tail: AtomicU32,
    cqes: [UnsafeCell<(u64, u32)>; ENTRIES as usize],
    buf_tail: AtomicU16,
    bufs: [UnsafeCell<u32>; ENTRIES as usize],
    slots: [UnsafeCell<u8>; 2],
}

impl Memory {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            sq_head: AtomicU32::new(0),
            sq_tail: AtomicU32::new(0),
            sqes: [UnsafeCell::new(0), UnsafeCell::new(0)],
            cq_head: AtomicU32::new(0),
            cq_tail: AtomicU32::new(0),
            cqes: [UnsafeCell::new((0, 0)), UnsafeCell::new((0, 0))],
            buf_tail: AtomicU16::new(0),
            bufs: [UnsafeCell::new(0), UnsafeCell::new(0)],
            slots: [UnsafeCell::new(0), UnsafeCell::new(0)],
        })
    }

    /// The kernel's take of the next submission once the program published it: the tail with
    /// `Acquire`, the entry, then the head with `Release`.
    fn kernel_take(&self, head: &mut u32) -> u64 {
        while self.sq_tail.load(Ordering::Acquire) == *head {
            hint::spin_loop();
            thread::yield_now();
        }
        let sqe = self.sqes[(*head % ENTRIES) as usize].with(|p| {
            // SAFETY: a loom cell, read through loom's tracked access.
            unsafe { *p }
        });
        *head = head.wrapping_add(1);
        self.sq_head.store(*head, Ordering::Release);
        sqe
    }

    /// The kernel's post of a completion once the program released room: the head with
    /// `Acquire`, the entry, then the tail with `Release`.
    fn kernel_post(&self, tail: &mut u32, user_data: u64, flags: u32) {
        while tail.wrapping_sub(self.cq_head.load(Ordering::Acquire)) >= ENTRIES {
            hint::spin_loop();
            thread::yield_now();
        }
        self.cqes[(*tail % ENTRIES) as usize].with_mut(|p| {
            // SAFETY: a loom cell, written through loom's tracked access.
            unsafe { *p = (user_data, flags) }
        });
        *tail = tail.wrapping_add(1);
        self.cq_tail.store(*tail, Ordering::Release);
    }

    /// The kernel's write into slot `i`, as a receive or a read into a fixed buffer does.
    fn kernel_write(&self, i: u32) {
        self.slots[i as usize].with_mut(|p| {
            // SAFETY: a loom cell; a race with the program's access is what loom reports.
            unsafe { *p = 1 }
        });
    }

    /// The program's write into slot `i`, as a fill, or the drop's unmap.
    fn program_write(&self, i: u32) {
        self.slots[i as usize].with_mut(|p| {
            // SAFETY: as `kernel_write`.
            unsafe { *p = 7 }
        });
    }

    /// The program's reap of the next completion, waiting for one: the real consumer's `peek`
    /// and `release`.
    fn reap(&self, cq: &mut Consumer) -> (u64, u32) {
        loop {
            if let Some(at) = cq.peek(&self.cq_tail) {
                let cqe = self.cqes[at as usize].with(|p| {
                    // SAFETY: as `kernel_take`.
                    unsafe { *p }
                });
                cq.release(&self.cq_head);
                return cqe;
            }
            hint::spin_loop();
            thread::yield_now();
        }
    }

    /// The program's push of `value` through the real producer, waiting for room.
    fn push(&self, sq: &mut Producer, value: u64) {
        while sq.vacant(&self.sq_head) == 0 {
            hint::spin_loop();
            thread::yield_now();
        }
        let at = sq.next();
        self.sqes[at as usize].with_mut(|p| {
            // SAFETY: as `program_write`.
            unsafe { *p = value }
        });
        sq.publish(&self.sq_tail);
    }
}

/// `OneHolder`, `KernelUnreachable` and `NoWriteAfterUnmap` through the submission and
/// completion queues: the program fills slot 0, pushes three operations on it in turn (the queue
/// wraps), and the kernel writes the slot for each and completes it; the program writes the slot
/// between operations only once the ledger has it back, and unmaps once nothing is in flight.
#[test]
fn a_slot_is_the_kernels_only_while_its_operation_is_in_flight() {
    model(|| {
        let m = Memory::new();
        let kernel = {
            let m = Arc::clone(&m);
            thread::spawn(move || {
                let (mut head, mut tail) = (0, 0);
                for _ in 0..3 {
                    let ud = m.kernel_take(&mut head);
                    m.kernel_write(0);
                    m.kernel_post(&mut tail, ud, 0);
                }
            })
        };
        let mut l = Ledger::new(1, 1, 4);
        let (mut sq, mut cq) = (Producer::new(ENTRIES, 0), Consumer::new(ENTRIES, 0));
        let (i, mut generation) = l.lend().expect("a send slot");
        for _ in 0..3 {
            l.check_lent(i, generation).expect("lent to the program");
            m.program_write(i);
            let mut op = OpBook::new(Owner::Program(1));
            op.slot = Some(i);
            let ud = l.begin(op);
            m.push(&mut sq, ud);
            assert!(l.check_lent(i, generation).is_err(), "the kernel's while in flight");
            let (got, _) = m.reap(&mut cq);
            let (ended, _) = l.end(got).expect("its own operation");
            assert_eq!(ended.slot, Some(i));
            generation = l.take(i);
        }
        assert_eq!(l.in_flight(), 0);
        kernel.join().expect("the kernel");
        m.program_write(i);
    });
}

/// Both queues wrap with the kernel and the program racing: the program pushes three entries
/// into two, reusing one only once the kernel's head says it was read, and reaps three
/// completions from two, which the kernel reuses only once the program's head says it was read.
#[test]
fn each_queue_reuses_an_entry_only_once_the_other_side_has_read_it() {
    model(|| {
        let m = Memory::new();
        let kernel = {
            let m = Arc::clone(&m);
            thread::spawn(move || {
                let (mut head, mut tail) = (0, 0);
                for _ in 0..3 {
                    let ud = m.kernel_take(&mut head);
                    m.kernel_post(&mut tail, ud, 0);
                }
            })
        };
        let (mut sq, mut cq) = (Producer::new(ENTRIES, 0), Consumer::new(ENTRIES, 0));
        for ud in 1..=3 {
            m.push(&mut sq, ud);
        }
        for ud in 1..=3 {
            assert_eq!(m.reap(&mut cq).0, ud);
        }
        kernel.join().expect("the kernel");
    });
}

/// `OneHolder` through a receive pool: the program publishes both slots to the buffer ring, the
/// kernel picks each (the tail with `Acquire`, then the entry), writes it, and completes with
/// its id; the program writes a picked slot only once the ledger has it, and republishes it.
#[test]
fn a_pooled_slot_is_the_kernels_until_a_completion_names_it() {
    model(|| {
        let m = Memory::new();
        let mut l = Ledger::new(0, 1, 4);
        let (g, first) = l.add_pool(2);
        let mut op = OpBook::new(Owner::Program(9));
        op.group = Some(g);
        op.multishot = true;
        let ud = l.begin(op);
        let kernel = {
            let m = Arc::clone(&m);
            thread::spawn(move || {
                let mut tail = 0;
                for head in 0..2_u16 {
                    while m.buf_tail.load(Ordering::Acquire) == head {
                        hint::spin_loop();
                        thread::yield_now();
                    }
                    let bid = m.bufs[usize::from(head) % 2].with(|p| {
                        // SAFETY: as `Memory::kernel_take`.
                        unsafe { *p }
                    });
                    m.kernel_write(bid);
                    m.kernel_post(&mut tail, ud, bid << 16);
                }
            })
        };
        let mut buf = Producer::new(ENTRIES, 0);
        for i in first..first + 2 {
            let at = buf.next();
            m.bufs[at as usize].with_mut(|p| {
                // SAFETY: as `Memory::program_write`.
                unsafe { *p = i }
            });
            buf.publish16(&m.buf_tail);
        }
        let mut cq = Consumer::new(ENTRIES, 0);
        for _ in 0..2 {
            let (got, flags) = m.reap(&mut cq);
            assert_eq!(got, ud);
            let bid = flags >> 16;
            assert_eq!(l.picked(g, bid, 1, 1), Some(()), "a slot the pool held");
            m.program_write(bid);
            let _ = l.release(bid);
        }
        kernel.join().expect("the kernel");
    });
}

/// `CountExact` and `ClosingEmpties`: two operations name an entry when the program unregisters
/// it; the kernel completes them in either order while the program reaps; the entry empties
/// exactly once, at the last end, and its count is always the operations not yet ended.
#[test]
fn a_closing_entry_empties_once_at_its_last_operations_end() {
    model(|| {
        let m = Memory::new();
        let mut l = Ledger::new(0, 1, 4);
        let i = l.vacant_entry().expect("an entry");
        let generation = l.opened(i, None);
        let mut sq = Producer::new(ENTRIES, 0);
        for token in 0..2 {
            let mut op = OpBook::new(Owner::Program(token));
            op.file = Some(i);
            let ud = l.begin(op);
            m.push(&mut sq, ud);
        }
        let kernel = {
            let m = Arc::clone(&m);
            thread::spawn(move || {
                let (mut head, mut tail) = (0, 0);
                let a = m.kernel_take(&mut head);
                let b = m.kernel_take(&mut head);
                m.kernel_post(&mut tail, b, 0);
                m.kernel_post(&mut tail, a, 0);
            })
        };
        assert_eq!(l.unregister(i, generation), Ok(Unregistered::Cancel));
        assert!(l.vacant_entry().is_none(), "a closing entry is not handed out");
        let mut cq = Consumer::new(ENTRIES, 0);
        let mut emptied = 0;
        for left in (0..2).rev() {
            let (got, _) = m.reap(&mut cq);
            let (_, ended) = l.end(got).expect("one of the two");
            if ended == Ended::EmptyNow {
                emptied += 1;
                assert_eq!(left, 0, "only the last end empties");
                l.empty(i, true);
            }
            assert_eq!(l.in_flight(), left);
        }
        assert_eq!(emptied, 1);
        assert_eq!(l.vacant_entry(), Some(i));
        kernel.join().expect("the kernel");
    });
}

/// `NoLostWake`: the submission thread says it sleeps, looks at the tail once more and sleeps if
/// nothing is there, while the program pushes and looks at the flag. Either the thread sees the
/// entry or the program sees that it must wake it.
#[test]
fn a_submission_thread_going_to_sleep_misses_no_entry() {
    model(|| {
        let m = Memory::new();
        let flags = Arc::new(AtomicU32::new(0));
        let kernel = {
            let (m, flags) = (Arc::clone(&m), Arc::clone(&flags));
            thread::spawn(move || {
                flags.store(SQ_NEED_WAKEUP, Ordering::Relaxed);
                fence(Ordering::SeqCst);
                m.sq_tail.load(Ordering::Acquire) == 0
            })
        };
        let mut sq = Producer::new(ENTRIES, 0);
        m.push(&mut sq, 1);
        let wakes = sq.asleep(&*flags);
        let sleeps = kernel.join().expect("the kernel");
        assert!(wakes || !sleeps, "the thread sleeps on an entry nobody wakes it for");
    });
}
