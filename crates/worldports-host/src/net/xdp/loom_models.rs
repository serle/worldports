//! loom models of an `AF_XDP` ring: the program's [`Producing`] and [`Consuming`] ends against
//! a modelled kernel thread running the other end, the slots in loom cells, so a slot read that
//! the orderings do not order after its write, or a write over an entry not yet read, is a race
//! loom reports. Run with
//! `RUSTFLAGS="--cfg worldports_loom" cargo test -p worldports-host --lib net::xdp::loom_models`.
//!
//! The properties:
//! - **`InOrderOnce`**: the consumer reads each entry the producer published once, in order.
//! - **`NoTornSlot`**: a slot is never read while it is written, nor written before its last
//!   entry was read (loom's cell check).
//! - **`NothingInvented`**: a burst on an empty ring takes nothing, on a full ring gives nothing.

use core::sync::atomic::Ordering;

use loom::{cell::UnsafeCell, hint, sync::Arc, sync::atomic::AtomicU32, thread};

use super::ring::{Consuming, Producing, Ring};

/// Two entries: enough to fill and to wrap.
const ENTRIES: u32 = 2;

/// A ring in loom's memory.
struct Memory {
    producer: AtomicU32,
    consumer: AtomicU32,
    slots: [UnsafeCell<u64>; ENTRIES as usize],
}

/// One side's hold on the ring.
#[derive(Clone)]
struct Shared(Arc<Memory>);

// SAFETY: `entries` is the constant 2, and both slots exist; a slot's cell is read or written
// under the ring's protocol, which is what the model checks.
unsafe impl Ring<u64> for Shared {
    fn entries(&self) -> u32 {
        ENTRIES
    }
    fn producer(&self, order: Ordering) -> u32 {
        self.0.producer.load(order)
    }
    fn set_producer(&self, v: u32, order: Ordering) {
        self.0.producer.store(v, order);
    }
    fn consumer(&self, order: Ordering) -> u32 {
        self.0.consumer.load(order)
    }
    fn set_consumer(&self, v: u32, order: Ordering) {
        self.0.consumer.store(v, order);
    }
    unsafe fn read(&self, index: u32) -> u64 {
        // SAFETY: loom checks that no write runs beside this read.
        self.0.slots[index as usize].with(|p| unsafe { *p })
    }
    unsafe fn write(&self, index: u32, v: u64) {
        // SAFETY: loom checks that nothing else touches the slot beside this write.
        self.0.slots[index as usize].with_mut(|p| unsafe { *p = v });
    }
}

/// A ring whose indices start at `start`, so the model wraps the `u32` when it is at its top.
fn memory(start: u32) -> Shared {
    Shared(Arc::new(Memory {
        producer: AtomicU32::new(start),
        consumer: AtomicU32::new(start),
        slots: [UnsafeCell::new(0), UnsafeCell::new(0)],
    }))
}

/// Runs `f` under loom with at most three preemptions: each side spins on the other's word, and
/// an unbounded search of the spins never ends.
fn model(f: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(f);
}

/// Pushes `items` in bursts as large as the ring takes, spinning while it is full.
fn push_all(end: &mut Producing<u64, Shared>, mut items: &[u64]) {
    while !items.is_empty() {
        let n = end.push(items);
        items = &items[n..];
        if n == 0 {
            hint::spin_loop();
            thread::yield_now();
        }
    }
}

/// Pops `want` entries in bursts of up to `burst`, spinning while the ring is empty.
fn pop_all(end: &mut Consuming<u64, Shared>, want: usize, burst: usize) -> Vec<u64> {
    let (mut got, mut out) = (Vec::new(), [0; 4]);
    while got.len() < want {
        let n = end.pop(&mut out[..burst]);
        got.extend_from_slice(&out[..n]);
        if n == 0 {
            hint::spin_loop();
            thread::yield_now();
        }
    }
    got
}

/// The program fills (fill, tx) and the kernel reads: five entries through a ring of two.
fn program_produces(start: u32) {
    model(move || {
        let ring = memory(start);
        // SAFETY: one producer, here, and one consumer, the kernel thread.
        let (mut program, mut kernel) = unsafe { (Producing::new(ring.clone()), Consuming::new(ring)) };
        let reader = thread::spawn(move || pop_all(&mut kernel, 5, 1));
        push_all(&mut program, &[1, 2, 3, 4, 5]);
        assert_eq!(reader.join().expect("the kernel thread"), [1, 2, 3, 4, 5]);
    });
}

/// The kernel fills (rx, completion) and the program reads, in bursts of two.
fn program_consumes(start: u32) {
    model(move || {
        let ring = memory(start);
        // SAFETY: one consumer, here, and one producer, the kernel thread.
        let (mut program, mut kernel) = unsafe { (Consuming::new(ring.clone()), Producing::new(ring)) };
        let writer = thread::spawn(move || {
            push_all(&mut kernel, &[1]);
            push_all(&mut kernel, &[2, 3, 4]);
        });
        assert_eq!(pop_all(&mut program, 4, 2), [1, 2, 3, 4]);
        writer.join().expect("the kernel thread");
        assert_eq!(program.pop(&mut [0; 2]), 0, "nothing is invented");
    });
}

#[test]
fn the_kernel_reads_each_entry_the_program_published_once_in_order() {
    program_produces(0);
}

#[test]
fn the_program_reads_each_entry_the_kernel_published_once_in_order() {
    program_consumes(0);
}

#[test]
fn both_hold_across_the_wrap_of_the_indices() {
    program_produces(u32::MAX);
    program_consumes(u32::MAX - 1);
}
