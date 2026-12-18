//! A UMEM over memory the caller mapped: the refusals that need no capability, and, with the
//! capabilities and a link, a frame's round trip over ordinary and huge pages.

use core::{ops::Range, ptr::NonNull};
use std::{
    io::{self, Write as _},
    sync::Arc,
    time::{Duration, Instant},
};

use worldports::{Frames, HandBackError, Leak, Mapped, Outgoing, Prot, Received, XdpBind, XdpChunkSize, XdpUmemConfig, prelude::*};
use worldports_host::{Host, LibcMapping, LibcXdpUmem};

use super::{
    lent::Pages,
    steer::{Steering, steer},
};

/// 64 chunks of 4096 bytes.
const SMALL: XdpUmemConfig = XdpUmemConfig {
    chunks: 64,
    chunk_size: XdpChunkSize::K4,
    headroom: 0,
    pages: worldports::PageSize::Base,
};

/// A share of a block: it keeps the block mapped while any share lives.
#[derive(Debug)]
struct Share(Arc<LibcMapping>);

impl Leak for Share {
    fn leak(self) {
        core::mem::forget(self);
    }
}

impl Mapping for Share {
    fn as_ptr(&self) -> *mut u8 {
        self.0.as_ptr()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    unsafe fn zero(&self, range: Range<usize>) {
        // SAFETY: the caller's promise, passed on unchanged.
        unsafe { self.0.zero(range) }
    }
}

// SAFETY: a share keeps the block alive, so its run stays mapped where it is; this file makes
// no `Os` call on a shared block and no reference into it.
unsafe impl Mapped for Share {}

fn say(line: &str) {
    // Straight to the process's stderr, past the test harness's capture.
    let _ = writeln!(io::stderr(), "{line}");
}

/// The refusal's code, and the mapping it handed back, checked to be the one given.
#[track_caller]
fn refused(at: *mut u8, answer: Result<LibcXdpUmem, HandBackError<LibcMapping>>) -> (Option<i32>, LibcMapping) {
    let back = answer.expect_err("a refusal");
    assert_eq!(back.value.as_ptr(), at, "the mapping handed back is the one given");
    (back.error.raw_os_error(), back.value)
}

/// A range the UMEM cannot be laid over is `EINVAL` before any call, so with no capability,
/// and every refusal hands the mapping back.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_umem_over_a_bad_range_is_einval_and_hands_the_mapping_back() {
    let net = Host.net();
    let map = Pages::Base.map(64 * 4096).expect("ordinary pages");
    let at = map.as_ptr();
    // Off a page boundary.
    let (code, map) = refused(at, net.xdp_umem_over(map, 2048, &XdpUmemConfig { chunks: 8, ..SMALL }));
    assert_eq!(code, Some(libc::EINVAL));
    // Past the mapping's end: one chunk too many, and a whole range beyond it.
    let (code, map) = refused(at, net.xdp_umem_over(map, 4096, &SMALL));
    assert_eq!(code, Some(libc::EINVAL));
    let (code, map) = refused(at, net.xdp_umem_over(map, 64 * 4096, &XdpUmemConfig { chunks: 1, ..SMALL }));
    assert_eq!(code, Some(libc::EINVAL));
    // No chunks, and headroom that leaves a chunk no room.
    let (code, map) = refused(at, net.xdp_umem_over(map, 0, &XdpUmemConfig { chunks: 0, ..SMALL }));
    assert_eq!(code, Some(libc::EINVAL));
    let (code, map) = refused(at, net.xdp_umem_over(map, 0, &XdpUmemConfig { headroom: 4096, ..SMALL }));
    assert_eq!(code, Some(libc::EINVAL));
    // The raw form checks the same, before any call.
    let off_a_page = NonNull::new(at.wrapping_add(2048)).expect("inside the mapping");
    // SAFETY: the range is inside `map`, which lives past the call, and nothing reads or
    // writes it; the call is refused before the kernel hears of it.
    let raw = unsafe { net.xdp_umem_over_raw(off_a_page, &XdpUmemConfig { chunks: 8, ..SMALL }) };
    assert_eq!(raw.err().and_then(|e| e.raw_os_error()), Some(libc::EINVAL));
    // A good range: refused only for want of the capability, with the mapping handed back, or
    // registered where the test holds it.
    match net.xdp_umem_over(map, 0, &SMALL) {
        Err(back) => {
            assert_eq!(back.error.raw_os_error(), Some(libc::EPERM));
            assert_eq!(back.value.as_ptr(), at);
        }
        Ok(umem) => assert_eq!((umem.chunks(), umem.as_ptr(), umem.len()), (64, at, 64 * 4096)),
    }
}

/// Binds a socket on `umem` to queue 0 of `ifindex`, waiting out a queue just left.
fn bind(umem: &LibcXdpUmem, ifindex: u32) -> (worldports_host::LibcXdpRx, worldports_host::LibcXdpTx) {
    loop {
        match Host.net().xdp_bind(umem, &XdpBind::new(ifindex, 0)) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => std::thread::sleep(Duration::from_millis(2)),
            answer => break answer.expect("a bound socket"),
        }
    }
}

/// Sends 32 frames from the socket on `peer` to the one on `ifindex`, both on `umem`, and
/// checks every byte that arrives.
fn round_trip(umem: &LibcXdpUmem, ifindex: u32, peer: u32) {
    let net = Host.net();
    let ((mut rx, _a_tx), (_b_rx, mut tx)) = (bind(umem, ifindex), bind(umem, peer));
    let _steered: Steering = steer(ifindex, 0, &rx).expect("steered");
    let (mut spare, mut out, mut got) = (Frames::<64>::new(umem), Outgoing::<64>::new(umem), Received::<64>::new(umem));
    assert_eq!(umem.issue(&mut spare), 64);
    let mut fill = Frames::<32>::new(umem);
    while let Some(frame) = (fill.room() > 0).then(|| spare.pop()).flatten() {
        fill.push(frame).expect("room");
    }
    assert_eq!(rx.fill(&mut fill), 32);
    let byte = |n: usize, at: usize| match at {
        0..12 => 0xff,
        12 => 0x88,
        13 => 0xb5,
        _ => ((n * 31 + at * 7) % 251).to_le_bytes()[0],
    };
    for n in 0..32 {
        let mut frame = spare.pop().expect("a chunk");
        for (at, b) in umem.bytes_mut(&mut frame)[..256].iter_mut().enumerate() {
            *b = byte(n, at);
        }
        out.push(frame, 0, 256).expect("room");
    }
    assert_eq!(tx.transmit(&mut out), 32);
    let (deadline, mut seen) = (Instant::now() + Duration::from_secs(5), 0);
    while seen < 32 {
        assert!(Instant::now() < deadline, "{seen} of 32 frames arrived in 5 s");
        if tx.needs_kick() {
            let _ = net.xdp_kick_tx(&tx).expect("kicked");
        }
        if rx.receive(&mut got) == 0 && rx.needs_kick() {
            let _ = net.xdp_kick_rx(&rx).expect("kicked");
        }
        while let Some(frame) = got.pop() {
            let bytes = frame.bytes(umem);
            assert_eq!(bytes.len(), 256);
            assert!(bytes.iter().enumerate().all(|(at, b)| *b == byte(seen, at)), "frame {seen} arrived with other bytes");
            seen += 1;
            drop(frame.into_frame());
        }
        tx.complete(&mut spare);
    }
}

/// The round trip over each kind of page the machine has, and what the kernel answers for a
/// mapping it cannot pin for writing and for a second UMEM over a range that has one.
pub(crate) fn over_a_link(ifindex: u32, peer: u32) {
    let net = Host.net();
    for pages in Pages::ALL {
        // Two huge pages where they are small enough to ask two of, so the UMEM starts on the
        // second: a range of the mapping, not the whole.
        let (len, offset) = if pages == Pages::Huge2M { (2 << 21, 1 << 21) } else { (64 * 4096 + 4096, 4096) };
        let map = match pages.map(len) {
            Ok(map) => map,
            Err(reason) => {
                say(&format!("a UMEM over the caller's {pages:?} pages: not run: {reason}"));
                continue;
            }
        };
        let (at, mapped) = (map.as_ptr(), map.len());
        // First by a share: the UMEM holds one, this test the other, and the block is this
        // test's alone again once the UMEM is dropped.
        let mut block = Arc::new(map);
        {
            let umem = net
                .xdp_umem_over(Share(Arc::clone(&block)), offset, &SMALL)
                .unwrap_or_else(|back| panic!("a UMEM over a share of {pages:?} pages: {}", back.error));
            assert_eq!((Arc::strong_count(&block), umem.as_ptr()), (2, at.wrapping_add(offset)));
            round_trip(&umem, ifindex, peer);
        }
        assert!(Arc::get_mut(&mut block).is_some(), "the UMEM's drop gives up its share");
        say(&format!(
            "a UMEM over a share of the caller's {pages:?} pages: 32 frames went round, every byte checked, and the block is the caller's after"
        ));
        let map = Arc::into_inner(block).expect("the one share left");
        let umem = net.xdp_umem_over(map, offset, &SMALL).unwrap_or_else(|back| panic!("a UMEM over {pages:?} pages: {}", back.error));
        assert_eq!((umem.as_ptr(), umem.len(), umem.chunks()), (at.wrapping_add(offset), 64 * 4096, 64));
        round_trip(&umem, ifindex, peer);
        say(&format!(
            "a UMEM over the caller's {pages:?} pages ({mapped:#x} bytes mapped, 64 chunks at {offset:#x}): 32 frames went round, every byte checked"
        ));
        // A second UMEM over the same memory, which only the raw form can ask for.
        let base = NonNull::new(umem.as_ptr()).expect("mapped");
        // SAFETY: not upheld on purpose, to read the kernel's answer: the range has a UMEM.
        // Neither UMEM's chunks are read or written from here on, and both are dropped before
        // the memory is unmapped (`again` here, `umem` at the end of the turn).
        let again = unsafe { net.xdp_umem_over_raw(base, &SMALL) };
        say(&format!("a second UMEM over the same {pages:?} pages answers {:?}", again.as_ref().map(|_| "a UMEM")));
        if let Err(e) = &again {
            catalogued("net.xdp_umem_over_raw", e);
        }
    }
    // A mapping that cannot be written.
    let map = Host.os().mmap_anon(64 * 4096, Prot::READ, worldports::MapFlags::PRIVATE).expect("a read-only mapping");
    let at = map.as_ptr();
    let (code, map) = refused(at, net.xdp_umem_over(map, 0, &SMALL));
    say(&format!("a UMEM over a read-only mapping answers errno {code:?}"));
    drop(map);
    let listed = worldports::CallFacts::system("net.xdp_umem_over").expect("a row").codes;
    assert!(code.is_some_and(|c| listed.iter().any(|l| l.1.get() == c)), "errno {code:?} is not in `net.xdp_umem_over`'s row");
}

/// Asserts `error`'s code is in the catalogue row of `entry`.
#[track_caller]
fn catalogued(entry: &str, error: &io::Error) {
    let listed = worldports::CallFacts::system(entry).expect("a row").codes;
    assert!(error.raw_os_error().is_some_and(|c| listed.iter().any(|l| l.1.get() == c)), "{error} is not in `{entry}`'s row");
}
