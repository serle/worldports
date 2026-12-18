//! The ring's fixed reads and writes of the caller's registered range: a write and a read through
//! slices of it, the entry held while a slice is out, each completion handing its slice back
//! once, and a slice of an entry given back refused.

use core::{
    mem,
    ptr::{self, NonNull},
    time::Duration,
};
use std::{format, io, vec, vec::Vec};

use super::{
    Booking, Breach,
    case::{Case, SOON},
};
use crate::{Booked, BufferIndex, BufferRelease, Completion, FixedSlice, MapFlags, Mapping, MemfdFlags, Os, Prot, RingConfig, RingOf, RingOp, RwFlags, Token, World};

/// The registered range: two pages, the first written out and the second read back into.
const PAGE: usize = 4096;

/// A ring with one entry for the caller's ranges.
fn one_buffer() -> RingConfig {
    RingConfig {
        entries: 8,
        recv_slots: 1,
        send_slots: 1,
        slot_len: 4096,
        files: 2,
        big_entries: false,
        buffers: 1,
        drop_within: Duration::from_secs(1),
        sq_poll: None,
    }
}

/// Registers `len` bytes at `addr` on `ring`.
#[expect(unsafe_code, reason = "the case hands the ring a mapping it made and keeps until the claim is back")]
fn registered<W: World>(w: &W, ring: &mut RingOf<W>, map: &<W::Os as Os>::Mapping) -> io::Result<BufferIndex> {
    let addr = NonNull::new(map.as_ptr()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a mapping at address 0"))?;
    // SAFETY: the case's own anonymous mapping, which it keeps mapped and does not touch through
    // a reference while a fixed operation names it, and unmaps only after the claim is back.
    unsafe { w.os().ring_register_buffer(ring, addr, map.len()) }
}

/// Fills the first page of `map` with `byte`, and zeroes the second.
#[expect(unsafe_code, reason = "bytes written through a mapping the case made, with no operation out")]
fn filled(map: &impl Mapping, byte: u8) {
    let first = map.as_ptr();
    let second = first.wrapping_add(PAGE);
    // SAFETY: the first page of a writable mapping of two pages, which the case made; no fixed
    // operation naming it is out, and no Rust reference points into it.
    unsafe { first.write_bytes(byte, PAGE) };
    // SAFETY: the second page of the same mapping, as above.
    unsafe { second.write_bytes(0, PAGE) };
}

/// Returns the second page of `map`.
#[expect(unsafe_code, reason = "bytes read through a mapping the case made, with no operation out")]
fn second_page(map: &impl Mapping) -> Vec<u8> {
    let mut out = vec![0; PAGE];
    // SAFETY: the second page of the two-page mapping, copied out without a reference into it;
    // the read into it was reaped, so the kernel writes it no more.
    unsafe { ptr::copy_nonoverlapping(map.as_ptr().wrapping_add(PAGE), out.as_mut_ptr(), PAGE) };
    out
}

/// One fixed operation's completion as the case reads it: its token, its result, the slice it
/// handed back, and whether a second take answered `None`.
type Reaped = (u64, Result<usize, io::ErrorKind>, Option<FixedSlice>, bool);

/// Waits for one completion and reads it.
fn one<W: World>(w: &W, case: &Case<W::Clock>, ring: &mut RingOf<W>) -> Result<Reaped, Breach> {
    let os = w.os();
    case.setup("os.ring_enter_by", os.ring_enter_by(ring, 1, case.after(SOON)))?;
    let Some(mut c) = case.setup("os.ring_next", os.ring_next(ring))? else {
        return Err(case.breach("os.ring_next", "posted no completion for a fixed operation before the deadline"));
    };
    let slice = c.take_fixed_slice();
    let again = c.take_fixed_slice().is_none();
    Ok((c.token().0, c.result().map_err(|e| e.kind()), slice, again))
}

/// Checks the release of a range given back: not released until a reap takes its tag, which no
/// `ring_next` hands out; then released, and drained once.
fn released_on_its_tag<W: World>(w: &W, case: &Case<W::Clock>, ring: &mut RingOf<W>, release: BufferRelease) -> Result<(), Breach> {
    let os = w.os();
    let early = case.setup("os.ring_buffer_released", os.ring_buffer_released(ring, release))?;
    case.ensure(!early, "os.ring_buffer_released", || "answered released before any reap took the registration's tag".into())?;
    let stats = case.setup("os.ring_stats", os.ring_stats(ring))?;
    case.ensure(stats.unpinning == 1, "os.ring_stats", || format!("counted {} entries unpinning, not 1", stats.unpinning))?;
    // The kernel posts the tag at the give-back itself when no operation holds the entry, so a
    // read of the program's completions reaps it without waiting.
    let token = case.setup("os.ring_next", os.ring_next(ring))?.map(|c| c.token().0);
    case.ensure(token.is_none(), "os.ring_next", || {
        format!("handed out completion {token:?} where only the registration's tag was posted")
    })?;
    let late = case.setup("os.ring_buffer_released", os.ring_buffer_released(ring, release))?;
    case.ensure(late, "os.ring_buffer_released", || "answered not released after the registration's tag was reaped".into())?;
    let mut out = Vec::new();
    let first = case.setup("os.ring_released_buffers", os.ring_released_buffers(ring, &mut out))?;
    let second = case.setup("os.ring_released_buffers", os.ring_released_buffers(ring, &mut out))?;
    case.ensure(first == 1 && second == 0 && out == [release], "os.ring_released_buffers", || {
        format!("drained {first} then {second} releases ({out:?}), not {release:?} once")
    })
}

/// Checks fixed reads and writes of a registered range.
///
/// A slice written to a file and read back into another slice moves the bytes; while a fixed
/// operation is pushed and not reaped, `ring_unregister_buffer` answers `ResourceBusy` and hands
/// the claim back; each completion hands its slice back once; the stats count the entry and the
/// operations out; once the claim is given back, a push naming a slice of it is refused with
/// `InvalidInput`, handing the operation back. The release the give-back answers reads as not
/// released until a reap takes the registration's tag, which `ring_next` never hands out, and is
/// drained once.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "the case makes fixed operations of its own mapping, which it keeps out of reach until each is reaped")]
pub fn ring_fixed_buffers<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("ring_fixed_buffers", w.clock()), w.os());
    let mut ring = case.setup("os.ring_setup", os.ring_setup(one_buffer()))?;
    let map = case.setup("os.mmap_anon", os.mmap_anon(2 * PAGE, Prot::READ | Prot::WRITE, MapFlags::PRIVATE))?;
    let fd = case.setup("os.memfd_create", os.memfd_create(c"ring-fixed", MemfdFlags::CLOEXEC))?;
    filled(&map, 0x5A);
    let mut held = Some(case.setup("os.ring_register_buffer", registered(w, &mut ring, &map))?);
    let file = match case.setup("os.ring_register", os.ring_register(&mut ring, &fd)) {
        Ok(file) => file,
        Err(breach) => {
            if let Some(buffer) = held.take()
                && let Err(e) = os.ring_unregister_buffer(&mut ring, buffer)
            {
                mem::forget(e.value);
            }
            return Err(breach);
        }
    };
    // SAFETY: the booking stands for the case's own mapping, posted only through the case's own
    // fixed operations, whose promise is made at each push.
    let (mut part, ledger) = unsafe { Booking::new(2 * PAGE) };
    let answer = (|| -> Result<Option<FixedSlice>, Breach> {
        let Some(buffer) = held.as_ref() else { unreachable!("the claim is held until the end") };
        let out = case.setup("os.ring_register_buffer", buffer.slice(0..PAGE, None))?;
        part.mark_posted();
        case.setup(
            "os.ring_push",
            // SAFETY: the case reaches the first page through no reference and writes none of it
            // until the write's completion is reaped below.
            os.ring_push(&mut ring, unsafe { RingOp::write_fixed(&file, 0, out, RwFlags::empty(), Token(1)) }).map_err(|e| e.error),
        )?;
        case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        let stats = case.setup("os.ring_stats", os.ring_stats(&ring))?;
        case.ensure(stats.buffers == 1 && stats.fixed_in_flight == 1, "os.ring_stats", || {
            format!("counted {} registered ranges and {} fixed operations out, not 1 and 1", stats.buffers, stats.fixed_in_flight)
        })?;
        let Some(buffer) = held.take() else { unreachable!("the claim is held until the end") };
        let kind = match os.ring_unregister_buffer(&mut ring, buffer) {
            Ok(_) => None,
            Err(e) => {
                held = Some(e.value);
                Some(e.error.kind())
            }
        };
        if kind == Some(io::ErrorKind::Unsupported) {
            return Err(case.unserved("os.ring_unregister_buffer"));
        }
        case.ensure(kind == Some(io::ErrorKind::ResourceBusy), "os.ring_unregister_buffer", || {
            format!("answered {kind:?} with a fixed write of the entry out, not `ResourceBusy`")
        })?;
        let (token, result, slice, again) = one(w, &case, &mut ring)?;
        part.unpost();
        case.ensure(token == 1 && result == Ok(PAGE), "os.ring_push", || {
            format!("the fixed write completed {token} with {result:?}, not 1 with {PAGE} bytes")
        })?;
        case.ensure(slice.is_some() && again, "os.ring_next", || {
            format!("the fixed write's completion handed back {slice:?}, then {}", if again { "nothing" } else { "another" })
        })?;
        let Some(buffer) = held.as_ref() else {
            return Err(case.breach("os.ring_unregister_buffer", "took the claim back with a fixed write of the entry out"));
        };
        let into = case.setup("os.ring_register_buffer", buffer.slice(PAGE..2 * PAGE, None))?;
        part.mark_posted();
        case.setup(
            "os.ring_push",
            // SAFETY: the case reaches the second page through no reference and touches none of it
            // until the read's completion is reaped below.
            os.ring_push(&mut ring, unsafe { RingOp::read_fixed(&file, 0, into, RwFlags::empty(), Token(2)) }).map_err(|e| e.error),
        )?;
        case.setup("os.ring_submit", os.ring_submit(&mut ring))?;
        let (token, result, back, _) = one(w, &case, &mut ring)?;
        part.unpost();
        case.ensure(token == 2 && result == Ok(PAGE), "os.ring_push", || {
            format!("the fixed read completed {token} with {result:?}, not 2 with {PAGE} bytes")
        })?;
        let read = second_page(&map);
        case.ensure(read.iter().all(|&b| b == 0x5A), "os.ring_push", || {
            "the fixed read did not bring back the bytes the fixed write wrote".into()
        })?;
        let stats = case.setup("os.ring_stats", os.ring_stats(&ring))?;
        case.ensure(stats.fixed_in_flight == 0, "os.ring_stats", || {
            format!("counted {} fixed operations out after both were reaped", stats.fixed_in_flight)
        })?;
        Ok(back)
    })();
    let unregistered = match held {
        Some(buffer) => case.setup(
            "os.ring_unregister_buffer",
            os.ring_unregister_buffer(&mut ring, buffer).map_err(|e| {
                mem::forget(e.value);
                e.error
            }),
        ),
        None => Err(case.breach("os.ring_unregister_buffer", "the claim was lost")),
    };
    let stale = match (answer, unregistered) {
        (Err(b), _) | (Ok(_), Err(b)) => Err(b),
        (Ok(back), Ok(release)) => Ok((back, release)),
    };
    let checked = stale.and_then(|(back, release)| {
        released_on_its_tag(w, &case, &mut ring, release)?;
        let Some(back) = back else { return Ok(()) };
        // SAFETY: the case's mapping stays mapped and out of reach of any reference until the case
        // ends, so a world that took the push wrongly would still write only the case's pages.
        let refused = os.ring_push(&mut ring, unsafe { RingOp::read_fixed(&file, 0, back, RwFlags::empty(), Token(3)) });
        let kind = refused.as_ref().err().map(|e| e.error.kind());
        case.ensure(kind == Some(io::ErrorKind::InvalidInput), "os.ring_push", || {
            format!("answered {kind:?} for a slice of a range given back, not `InvalidInput`")
        })
    });
    let _ = os.ring_unregister(&mut ring, file).map_err(|e| mem::forget(e.value));
    drop(part);
    checked.and_then(|()| case.ensure(ledger.abandoned() == 0, "os.ring_push", || "a booked part was left posted".into()))
}
