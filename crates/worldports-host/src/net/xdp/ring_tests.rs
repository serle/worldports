//! The ring ends against a kernel's end in ordinary memory: the same [`Words`] the mapped rings
//! use, laid out at the kernel's offsets over a heap buffer, with the other end run by the test.

use core::{
    ptr::NonNull,
    sync::atomic::Ordering::{Relaxed, Release},
};

use super::{
    ring::{Consuming, Producing, Ring},
    words::{RingOffsets, Words, offsets_of},
};
use worldports::XdpDesc;

/// The offsets Linux answers for every ring.
const AT: RingOffsets = RingOffsets {
    producer: 0,
    consumer: 0x80,
    desc: 0x140,
    flags: 0xc4,
};

/// A ring in heap memory, 8-aligned as a mapped page is, and its words.
struct Memory<T> {
    words: Words<T>,
    _buf: Vec<u64>,
}

impl<T: Copy> Memory<T> {
    /// A ring of `entries` whose two indices start at `start`.
    fn new(entries: u32, start: u32) -> Self {
        let len = AT.region(entries, size_of::<T>()).expect("a small region");
        let mut buf = vec![0u64; len.div_ceil(8)];
        let base = NonNull::new(buf.as_mut_ptr().cast::<u8>()).expect("a live buffer");
        // SAFETY: `buf` is `len` readable and writable bytes that stay where they are while
        // `Memory` holds the vector, reached through these words only.
        let words = unsafe { Words::at(base, len, &AT, entries) }.expect("the layout fits");
        words.set_producer(start, Relaxed);
        words.set_consumer(start, Relaxed);
        Self { words, _buf: buf }
    }

    /// The program's producing end and the kernel's consuming end.
    fn fill_like(&self) -> (Producing<T, Words<T>>, Consuming<T, Words<T>>) {
        // SAFETY: the one producer of the ring; its consumer is the end made next, which reads
        // only what was published to it.
        let producing = unsafe { Producing::new(self.words) };
        // SAFETY: the one consumer of the ring, beside its one producer.
        let consuming = unsafe { Consuming::new(self.words) };
        (producing, consuming)
    }

    /// The program's consuming end and the kernel's producing end.
    fn rx_like(&self) -> (Consuming<T, Words<T>>, Producing<T, Words<T>>) {
        let (producing, consuming) = self.fill_like();
        (consuming, producing)
    }
}

#[test]
fn a_burst_takes_what_fits_and_leaves_the_rest() {
    let ring = Memory::<u64>::new(4, 0);
    let (mut program, mut kernel) = ring.fill_like();
    assert_eq!(program.push(&[10, 11, 12, 13, 14, 15]), 4, "a ring of 4 takes 4 of 6");
    assert_eq!(program.push(&[14, 15]), 0, "full");
    assert_eq!(program.push(&[]), 0);
    let mut out = [0; 3];
    assert_eq!((kernel.pop(&mut out), out), (3, [10, 11, 12]));
    assert_eq!(program.push(&[14, 15, 16, 17]), 3, "the three the kernel released");
    let mut out = [0; 8];
    assert_eq!(kernel.pop(&mut out), 4);
    assert_eq!(out[..4], [13, 14, 15, 16]);
    assert_eq!(kernel.pop(&mut out), 0, "empty");
}

#[test]
fn the_indices_wrap_past_the_top_of_a_u32() {
    let ring = Memory::<u64>::new(4, u32::MAX - 2);
    let (mut program, mut kernel) = ring.fill_like();
    let mut out = [0; 4];
    for round in 0..5u64 {
        let items = [round * 10, round * 10 + 1, round * 10 + 2];
        assert_eq!(program.push(&items), 3);
        assert_eq!(kernel.pop(&mut out), 3);
        assert_eq!(out[..3], items);
    }
    assert_eq!((ring.words.producer(Relaxed), ring.words.consumer(Relaxed)), (12, 12), "fifteen entries past u32::MAX - 2");
}

#[test]
fn a_consumer_sees_only_what_was_published_in_order() {
    let ring = Memory::<XdpDesc>::new(8, 0);
    let (mut program, mut kernel) = ring.rx_like();
    let desc = |n: u32| XdpDesc {
        addr: u64::from(n) * 2048 + 256,
        len: 60 + n,
        options: 0,
    };
    let mut out = [XdpDesc::default(); 16];
    assert_eq!(program.pop(&mut out), 0, "nothing arrived");
    let arrived: Vec<XdpDesc> = (0..8).map(desc).collect();
    assert_eq!(kernel.push(&arrived), 8);
    assert_eq!(kernel.push(&arrived), 0, "the kernel's end is full too: a frame is dropped");
    assert_eq!(program.pop(&mut out[..5]), 5, "a batch smaller than what is ready");
    assert_eq!(program.pop(&mut out[5..]), 3, "the rest, into a batch with room to spare");
    assert_eq!(out[..8], arrived[..]);
    assert_eq!(kernel.push(&arrived[..2]), 2, "released entries are free again");
    assert_eq!((program.pop(&mut out), out[0], out[1]), (2, desc(0), desc(1)));
}

#[test]
fn a_burst_that_fits_the_known_room_loads_nothing_of_the_other_side() {
    let ring = Memory::<u64>::new(8, 0);
    let (mut program, _kernel) = ring.fill_like();
    assert_eq!(program.push(&[1, 2]), 2);
    // The consumer's word says anything: a producer that knows of room for 6 does not read it.
    ring.words.set_consumer(1000, Relaxed);
    assert_eq!(program.push(&[3, 4, 5, 6, 7, 8]), 6);
    ring.words.set_consumer(2, Relaxed);
    assert_eq!(program.push(&[9, 10, 11]), 2, "out of known room, it reads the word: two released");
}

#[test]
fn the_flags_word_is_the_kernels_request_for_a_kick() {
    let ring = Memory::<u64>::new(2, 0);
    assert!(!ring.words.needs_wakeup());
    ring.words.set_needs_wakeup(true);
    assert!(ring.words.needs_wakeup());
    ring.words.set_needs_wakeup(false);
    assert!(!ring.words.needs_wakeup());
}

#[test]
fn a_layout_outside_the_region_is_refused() {
    let mut buf = vec![0u64; 64];
    let base = NonNull::new(buf.as_mut_ptr().cast::<u8>()).expect("a live buffer");
    let at = |entries: u32, len: usize, offsets: RingOffsets| {
        // SAFETY: `buf` is 512 readable and writable bytes, and no ring made here is used.
        unsafe { Words::<u64>::at(base, len, &offsets, entries) }.map(drop).map_err(|e| e.raw_os_error())
    };
    assert_eq!(at(4, 512, AT), Ok(()));
    assert_eq!(at(3, 512, AT), Err(Some(libc::EINVAL)), "no power of two");
    assert_eq!(at(0, 512, AT), Err(Some(libc::EINVAL)));
    assert_eq!(at(32, 512, AT), Err(Some(libc::EINVAL)), "the slots pass the end");
    assert_eq!(at(4, 512, RingOffsets { flags: 510, ..AT }), Err(Some(libc::EINVAL)), "a word passes the end");
    assert_eq!(at(4, 512, RingOffsets { consumer: 0x81, ..AT }), Err(Some(libc::EINVAL)), "a word is misaligned");
    assert_eq!(at(4, 512, RingOffsets { desc: 0x144, ..AT }), Err(Some(libc::EINVAL)), "the slots are misaligned");
    assert_eq!(at(4, 512, RingOffsets { producer: u64::MAX, ..AT }), Err(Some(libc::EINVAL)));
}

#[test]
fn the_kernels_offsets_are_read_in_its_order() {
    let mut bytes = [0u8; 128];
    for (i, word) in bytes.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        *word = (i as u64 * 3).to_ne_bytes();
    }
    let [rx, tx, fill, completion] = offsets_of(&bytes).expect("128 bytes");
    assert_eq!((rx.producer, rx.consumer, rx.desc, rx.flags), (0, 3, 6, 9));
    assert_eq!((tx.producer, fill.consumer, completion.flags), (12, 27, 45));
    assert_eq!(offsets_of(&bytes[..96]), None, "the layout of a kernel before the flags word");
}

/// A receive half over rings in ordinary memory, with the kernel's ends beside it: what the
/// measurement below runs the contract's token bursts on.
struct FakeRx {
    tag: worldports::XdpTag,
    rx: Consuming<XdpDesc, Words<XdpDesc>>,
    fill: Producing<u64, Words<u64>>,
}

impl core::fmt::Debug for FakeRx {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("FakeRx")
    }
}

// SAFETY: the tests' own rings over plain words: no UMEM's memory stands behind the tag, and the
// frames the tests receive are read as numbers only, never as bytes.
unsafe impl worldports::XdpRx for FakeRx {
    fn tag(&self) -> worldports::XdpTag {
        self.tag
    }
    fn chunk_size(&self) -> u32 {
        2048
    }
    fn zero_copy(&self) -> bool {
        false
    }
    fn need_wakeup(&self) -> bool {
        true
    }
    fn needs_kick(&self) -> bool {
        self.fill.ring().needs_wakeup()
    }
    unsafe fn fill_addrs(&mut self, addrs: &[u64]) -> usize {
        self.fill.push(addrs)
    }
    fn receive_descs(&mut self, descs: &mut [XdpDesc]) -> usize {
        self.rx.pop(descs)
    }
}

/// A driver that counts completions of frames the socket never sent leaves the producer's
/// index ahead of the slots the kernel writes. An end that discounts what was counted before
/// it could send reads each address from the slot it was written in, and releases only what it
/// read.
#[test]
fn completions_counted_before_a_frame_was_sent_are_discounted() {
    let memory = Memory::<u64>::new(8, 0);
    let words = memory.words;
    // Three completions of another socket's frames: counted, and no slot written.
    words.set_producer(3, Relaxed);
    // SAFETY: the one consumer of the ring. Its producer is played below, and writes a slot
    // before it publishes it.
    let mut completion = unsafe { Consuming::new(words) };
    assert_eq!(completion.discount_published(), 3);
    let mut out = [u64::MAX; 8];
    assert_eq!(completion.pop(&mut out), 0);
    // The kernel writes at a count of its own, from 0, and publishes by adding to the index:
    // 20 entries, so twice round the ring.
    for n in 0u32..20 {
        let addr = 0x1000 * u64::from(n + 1);
        // SAFETY: the slot is below the ring's 8, and the entry before it in this slot was
        // read and released eight rounds ago.
        unsafe { words.write(n & 7, addr) };
        words.set_producer(words.producer(Relaxed) + 1, Release);
        assert_eq!((completion.pop(&mut out), out[0]), (1, addr));
    }
    assert_eq!(words.consumer(Relaxed), 20, "the kernel counts its room in the entries it wrote");
}

/// With need-wakeup a half asks for a kick when its ring's flag word does. Without it the word
/// is not read: the receive half never asks, and the transmit half always does, whatever the
/// mode (a zero-copy socket bound without need-wakeup sent nothing until kicked).
#[test]
fn a_half_bound_without_need_wakeup_does_not_read_the_flag() {
    use super::{rx_needs_kick, tx_needs_kick};
    for asked in [false, true] {
        assert_eq!(rx_needs_kick(true, || asked), asked);
        assert_eq!(tx_needs_kick(true, || asked), asked);
    }
    let unread = || -> bool { panic!("the flag word of a ring bound without need-wakeup was read") };
    assert!(!rx_needs_kick(false, unread));
    assert!(tx_needs_kick(false, unread));
}

/// The token bursts move the same entries as the raw ones, through the containers.
#[test]
fn the_token_bursts_run_over_the_same_rings() {
    use worldports::{Frame, Frames, Received, XdpRx as _};
    let (fill_ring, rx_ring) = (Memory::<u64>::new(8, 0), Memory::<XdpDesc>::new(8, 0));
    let ((fill, mut kernel_fill), (rx, mut kernel_rx)) = (fill_ring.fill_like(), rx_ring.rx_like());
    let mut half = FakeRx {
        tag: worldports::XdpTag::next().expect("a tag"),
        rx,
        fill,
    };
    // SAFETY: the tag and the chunk size are the fake half's, and its "UMEM" is never read.
    let mut give = unsafe { Frames::<4>::with_tag(half.tag, 2048) };
    // SAFETY: as `give`.
    let mut got = unsafe { Received::<4>::with_tag(half.tag, 2048) };
    for chunk in 0..4u64 {
        // SAFETY: no memory stands behind these tokens: nothing reads through them.
        give.push(unsafe { Frame::from_raw(chunk * 2048, half.tag.get()) }).expect("room");
    }
    assert_eq!((half.fill(&mut give), give.len()), (4, 0));
    let mut addrs = [0u64; 4];
    assert_eq!(kernel_fill.pop(&mut addrs), 4);
    // The kernel receives into the chunks it took, 256 bytes into each.
    let arrived = addrs.map(|addr| XdpDesc {
        addr: addr + 256,
        len: 100,
        options: 0,
    });
    assert_eq!(kernel_rx.push(&arrived), 4);
    assert_eq!(half.receive(&mut got), 4);
    let frames: Vec<_> = got.drain().map(|f| (f.offset(), f.len(), f.into_frame().addr())).collect();
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|(offset, len, addr)| (*offset, *len) == (256, 100) && addr % 2048 == 0));
}

/// Measures a burst of 64 in release: the raw ends, and the token bursts over them, against a
/// kernel's end that only moves its index. Run with
/// `cargo test --release -p worldports-host --lib net::xdp::ring_tests::burst_cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, run by hand in release"]
fn burst_cost() {
    use core::hint::black_box;
    use std::{io::Write as _, time::Instant};
    use worldports::{Frames, Received, XdpRx as _};
    const ROUNDS: u32 = 2_000_000;
    let (fill_ring, rx_ring) = (Memory::<u64>::new(2048, 0), Memory::<XdpDesc>::new(2048, 0));
    let ((fill, _), (rx, _)) = (fill_ring.fill_like(), rx_ring.rx_like());
    let tag = worldports::XdpTag::next().expect("a tag");
    let mut half = FakeRx { tag, rx, fill };
    let mut per_frame = |name: &str, mut round: Box<dyn FnMut(&mut FakeRx) + '_>| {
        let start = Instant::now();
        for _ in 0..ROUNDS {
            round(&mut half);
        }
        let ns = start.elapsed().as_secs_f64() * 1e9 / f64::from(ROUNDS) / 64.0;
        let _ = writeln!(std::io::stderr(), "{name}: {ns:.3} ns a frame");
    };
    let (fill_words, rx_words) = (fill_ring.words, rx_ring.words);
    let addrs: [u64; 64] = core::array::from_fn(|i| i as u64 * 2048);
    per_frame(
        "fill, raw addresses",
        Box::new(|half| {
            // SAFETY: no kernel reads these addresses, and no memory stands behind them.
            black_box(unsafe { half.fill_addrs(black_box(&addrs)) });
            fill_words.set_consumer(fill_words.producer(Relaxed), Release);
        }),
    );
    let mut descs = [XdpDesc::default(); 64];
    per_frame(
        "receive, raw descriptors",
        Box::new(|half| {
            rx_words.set_producer(rx_words.producer(Relaxed).wrapping_add(64), Release);
            black_box(half.receive_descs(black_box(&mut descs)));
        }),
    );
    // SAFETY: the tag and the chunk size are the fake half's, and its "UMEM" is never read.
    let mut frames = unsafe { Frames::<64>::with_tag(tag, 2048) };
    // SAFETY: as `frames`.
    let mut got = unsafe { Received::<64>::with_tag(tag, 2048) };
    per_frame(
        "receive into tokens, each popped, then fill from tokens",
        Box::new(|half| {
            rx_words.set_producer(rx_words.producer(Relaxed).wrapping_add(64), Release);
            black_box(half.receive(&mut got));
            for frame in got.drain() {
                black_box(frame.len());
                let _ = frames.push(frame.into_frame());
            }
            black_box(half.fill(&mut frames));
            fill_words.set_consumer(fill_words.producer(Relaxed), Release);
        }),
    );
}

/// A UMEM is laid over whole chunks from a page boundary, each with room after its headroom.
#[test]
fn a_range_for_a_umem_is_whole_chunks_from_a_page_boundary() {
    use super::calls::umem_range;
    use worldports::{PageSize, XdpChunkSize, XdpUmemConfig};
    let cfg = |chunks, chunk_size, headroom| XdpUmemConfig {
        chunks,
        chunk_size,
        headroom,
        pages: PageSize::Base,
    };
    let page = crate::linux::os::page_size();
    let refused = |at, cfg: XdpUmemConfig| umem_range(at, &cfg).err().and_then(|e| e.raw_os_error()) == Some(libc::EINVAL);
    assert_eq!(umem_range(page * 3, &cfg(64, XdpChunkSize::K4, 0)).ok(), Some(64 * 4096));
    assert_eq!(umem_range(0, &cfg(3, XdpChunkSize::K2, 2047)).ok(), Some(3 * 2048));
    assert!(refused(page + 2048, cfg(64, XdpChunkSize::K4, 0)), "off a page boundary");
    assert!(refused(page, cfg(0, XdpChunkSize::K4, 0)), "no chunks");
    assert!(refused(page, cfg(1, XdpChunkSize::K2, 2048)), "headroom that fills the chunk");
    assert!(refused(usize::MAX - page + 1, cfg(2, XdpChunkSize::K4, 0)), "a range past the address space");
}
