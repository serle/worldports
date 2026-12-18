//! UMEM tags: every implementation of `XdpUmem` draws from one allocator, so no two UMEMs of the
//! process share a tag and a token of one is refused by every other.
//!
//! A simulated UMEM over heap memory stands beside the host's: the case the shared allocator is
//! for, where a second implementation numbering its own UMEMs would collide with the host's.
//!
//! Doors: `XdpTag::next`, `XdpUmem::tag`, `Frames::new`, `LibcXdpUmem`.

use core::{cell::UnsafeCell, ops::Range};
use std::{
    fmt,
    panic::{self, AssertUnwindSafe},
    sync::atomic::{AtomicU32, Ordering},
};

use worldports::{Frame, Frames, XdpTag, XdpUmem, XdpUmemConfig, prelude::*};
use worldports_host::Host;

/// A UMEM of heap memory, as a simulated world or a test double makes one.
struct HeapUmem {
    tag: XdpTag,
    memory: Box<[UnsafeCell<u8>]>,
    unissued: AtomicU32,
}

impl HeapUmem {
    const CHUNK: u32 = 2048;
    const CHUNKS: u32 = 4;

    fn new() -> Self {
        let len = (Self::CHUNK * Self::CHUNKS) as usize;
        Self {
            tag: XdpTag::next().expect("a tag"),
            memory: (0..len).map(|_| UnsafeCell::new(0)).collect(),
            unissued: AtomicU32::new(0),
        }
    }

    /// The start of `frame`'s chunk, after the checks the contract asks for.
    fn chunk(&self, frame: &Frame) -> *mut u8 {
        assert_eq!(frame.tag(), self.tag.get(), "a frame of another UMEM");
        let at = usize::try_from(frame.addr()).expect("an address");
        assert!(at % Self::CHUNK as usize == 0 && at + Self::CHUNK as usize <= self.memory.len(), "not a chunk");
        self.memory[at].get()
    }
}

impl fmt::Debug for HeapUmem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HeapUmem(tag {})", self.tag)
    }
}

// SAFETY: the tag is drawn with `XdpTag::next` for this UMEM alone; the chunk size is a constant
// power of two and `CHUNKS × CHUNK` is the memory's length; `take_unissued` advances an atomic
// cursor capped at `CHUNKS`, so it answers each index below `chunks()` once, and `taken` reads it;
// `bytes` and `bytes_mut` check the frame's tag and alignment and slice its chunk.
#[expect(unsafe_code, reason = "a UMEM implementation promises the trait's minting rules")]
unsafe impl XdpUmem for HeapUmem {
    fn tag(&self) -> XdpTag {
        self.tag
    }
    fn chunk_size(&self) -> u32 {
        Self::CHUNK
    }
    fn chunks(&self) -> u32 {
        Self::CHUNKS
    }
    fn as_ptr(&self) -> *mut u8 {
        UnsafeCell::raw_get(self.memory.as_ptr())
    }
    fn len(&self) -> usize {
        self.memory.len()
    }
    fn bytes<'a>(&'a self, frame: &'a Frame) -> &'a [u8] {
        #[expect(unsafe_code, reason = "a chunk's bytes, while its token is borrowed")]
        // SAFETY: the chunk is inside the memory (checked), and the shared borrow of its only
        // token keeps every `&mut` to it away.
        unsafe {
            core::slice::from_raw_parts(self.chunk(frame), Self::CHUNK as usize)
        }
    }
    fn bytes_mut<'a>(&'a self, frame: &'a mut Frame) -> &'a mut [u8] {
        #[expect(unsafe_code, reason = "a chunk's bytes, while its token is borrowed mutably")]
        // SAFETY: as `bytes`, with the token borrowed mutably, so no other borrow of the chunk
        // lives.
        unsafe {
            core::slice::from_raw_parts_mut(self.chunk(frame), Self::CHUNK as usize)
        }
    }
    fn take_unissued(&self, max: u32) -> Range<u32> {
        let from = self.unissued.update(Ordering::Relaxed, Ordering::Relaxed, |n| n.saturating_add(max).min(Self::CHUNKS));
        from..from.saturating_add(max).min(Self::CHUNKS)
    }
    fn taken(&self) -> u32 {
        self.unissued.load(Ordering::Relaxed)
    }
}

/// Two simulated UMEMs and the host's (when the process may make one) hold three tags, and the
/// simulated ones issue the same chunk addresses under different tags.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn two_implementations_never_share_a_tag() {
    let (a, b) = (HeapUmem::new(), HeapUmem::new());
    assert_ne!(a.tag(), b.tag());
    let host = Host.net().xdp_umem(&XdpUmemConfig::default());
    if let Ok(host) = &host {
        assert!(host.tag() != a.tag() && host.tag() != b.tag(), "the host's UMEM drew a simulated one's tag");
    }
    let (mut from_a, mut from_b) = (Frames::<4>::new(&a), Frames::<4>::new(&b));
    assert_eq!((a.issue(&mut from_a), b.issue(&mut from_b)), (4, 4));
    let (mut fa, mut fb) = (from_a.pop().expect("a frame"), from_b.pop().expect("a frame"));
    assert_eq!(fa.addr(), fb.addr());
    a.bytes_mut(&mut fa)[0] = 1;
    b.bytes_mut(&mut fb)[0] = 2;
    assert_eq!((a.bytes(&fa)[0], b.bytes(&fb)[0]), (1, 2));
    // A token of one UMEM is refused by the other's container and by the other's bytes.
    let pushed = panic::catch_unwind(AssertUnwindSafe(|| from_b.push(fa)));
    assert!(pushed.is_err(), "a container took another UMEM's frame");
    let read = panic::catch_unwind(AssertUnwindSafe(|| a.bytes(&fb).len()));
    assert!(read.is_err(), "a UMEM answered another UMEM's chunk");
    if let Ok(host) = &host {
        let read = panic::catch_unwind(AssertUnwindSafe(|| host.bytes(&fb).len()));
        assert!(read.is_err(), "the host's UMEM answered a simulated one's chunk");
    }
}

/// Threads drawing at once each get a tag no other drew.
#[test]
fn tags_drawn_at_once_are_all_different() {
    let drawn: Vec<u16> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..8).map(|_| s.spawn(|| (0..64).map(|_| XdpTag::next().expect("a tag").get()).collect::<Vec<_>>())).collect();
        handles.into_iter().flat_map(|h| h.join().expect("a drawing thread")).collect()
    });
    let mut sorted = drawn.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), drawn.len());
}
