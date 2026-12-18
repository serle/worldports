//! The case of a UMEM laid over memory the caller mapped.

use core::ptr::NonNull;
use std::{
    format,
    io::{self, ErrorKind},
    sync::Arc,
};

use super::{Breach, case::Case};
use crate::{Frames, HandBackError, Leak, MapFlags, Mapped, Mapping, MappingOf, Net, Os, Prot, World, XdpChunkSize, XdpUmem, XdpUmemConfig, XdpUmemOf};

const OVER: &str = "net.xdp_umem_over";
const OVER_RAW: &str = "net.xdp_umem_over_raw";
const MMAP: &str = "os.mmap_anon";

/// Eight chunks of 4096 bytes.
const EIGHT: XdpUmemConfig = XdpUmemConfig {
    chunks: 8,
    chunk_size: XdpChunkSize::K4,
    headroom: 0,
    pages: crate::PageSize::Base,
};

/// A share of a mapping: it keeps the mapping mapped while any share lives, and frees nothing
/// of its own when dropped. What a crate above passes to register one block with two devices.
#[derive(Debug)]
struct Share<M>(Arc<M>);

impl<M: Mapping> Leak for Share<M> {
    fn leak(self) {
        core::mem::forget(self);
    }
}

impl<M: Mapping> Mapping for Share<M> {
    fn as_ptr(&self) -> *mut u8 {
        self.0.as_ptr()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    #[expect(unsafe_code, reason = "the trait's own `unsafe fn`, passed on")]
    unsafe fn zero(&self, range: core::ops::Range<usize>) {
        // SAFETY: the caller's promise, passed on unchanged.
        unsafe { self.0.zero(range) }
    }
}

// SAFETY: a share keeps the mapping alive, so its run stays mapped where it is; the case makes
// no `Os` call on the mapping and no reference into it while a share is out.
#[expect(unsafe_code, reason = "the case upholds `Mapped`'s contract for its shares, as the SAFETY comment says")]
unsafe impl<M: Mapping> Mapped for Share<M> {}

/// The mapping a refusal handed back, once the refusal is checked: the mapping given, refused
/// as `InvalidInput`. A world that does not serve the call is a set-up breach.
fn handed_back<W: World>(case: &Case<W::Clock>, at: *mut u8, what: &str, answer: Result<XdpUmemOf<W>, HandBackError<MappingOf<W>>>) -> Result<MappingOf<W>, Breach> {
    let Err(HandBackError { error, value }) = answer else {
        return Err(case.breach(OVER, format!("made a UMEM over {what}")));
    };
    let error = case.served(OVER, Err::<(), _>(error))?.expect_err("the refusal passed in");
    case.ensure(error.kind() == ErrorKind::InvalidInput && value.as_ptr() == at, OVER, || {
        format!(
            "answered {error:?} and handed back the mapping at {:p} for {what}, where it is `InvalidInput` with the mapping at {at:p}",
            value.as_ptr()
        )
    })?;
    Ok(value)
}

/// Checks the UMEM `umem` is `EIGHT`'s chunks at `base`, and issues each once.
fn is_eight<W: World>(case: &Case<W::Clock>, call: &'static str, umem: &XdpUmemOf<W>, base: *mut u8) -> Result<(), Breach> {
    case.ensure(umem.chunks() == 8 && umem.chunk_size() == 4096 && umem.len() == 8 * 4096 && umem.as_ptr() == base, call, || {
        format!(
            "made {} chunks of {} bytes in {} bytes at {:p}, where 8 of 4096 at {base:p} were asked for",
            umem.chunks(),
            umem.chunk_size(),
            umem.len(),
            umem.as_ptr()
        )
    })?;
    let mut frames = Frames::<16>::new(umem);
    let (first, again) = (umem.issue(&mut frames), umem.issue(&mut frames));
    case.ensure(first == 8 && again == 0, call, || format!("issued {first} chunks, then {again}, where a UMEM of 8 issues 8, once"))?;
    while let Some(mut frame) = frames.pop() {
        let fill = frame.addr().to_le_bytes()[1];
        umem.bytes_mut(&mut frame).fill(fill);
        case.ensure(umem.bytes(&frame).iter().all(|b| *b == fill), call, || {
            "a chunk's bytes, written through its token, read back changed".into()
        })?;
    }
    Ok(())
}

/// A share of a mapping is taken as the mapping is: the UMEM holds one share while the case
/// holds another, the block is at the same address all the while, and the UMEM's drop gives up
/// its share and nothing else, so the block is the case's alone again and a second UMEM can be
/// laid over it. A refusal hands the share back.
fn shared<W: World>(case: &Case<W::Clock>, w: &W) -> Result<(), Breach> {
    let page = w.os().page_size().get();
    let mut block = Arc::new(case.setup(MMAP, w.os().mmap_anon(page + 8 * 4096, Prot::READ_WRITE, MapFlags::PRIVATE))?);
    let at = block.as_ptr();
    let Err(back) = w.net().xdp_umem_over(Share(Arc::clone(&block)), 1, &EIGHT) else {
        return Err(case.breach(OVER, "made a UMEM over a share's range that starts off a page boundary"));
    };
    drop(back);
    for round in 0..2 {
        match w.net().xdp_umem_over(Share(Arc::clone(&block)), page, &EIGHT) {
            Ok(umem) => {
                case.ensure(Arc::strong_count(&block) == 2 && block.as_ptr() == at, OVER, || {
                    format!("a UMEM over a share holds {} shares of the block, where it holds the one it was given", Arc::strong_count(&block) - 1)
                })?;
                is_eight::<W>(case, OVER, &umem, at.wrapping_add(page))?;
            }
            Err(back) => case.ensure(back.error.kind() == ErrorKind::PermissionDenied && back.value.as_ptr() == at, OVER, || {
                format!(
                    "answered {:?} for a share, where a UMEM is made, or refused with `PermissionDenied` and the share handed back",
                    back.error
                )
            })?,
        }
        case.ensure(Arc::get_mut(&mut block).is_some_and(|map| map.as_ptr() == at), OVER, || {
            format!("round {round}: the block is not the caller's alone after the UMEM over its share was dropped")
        })?;
    }
    Ok(())
}

/// Checks that a UMEM over the caller's mapping takes the mapping when it is made and hands it
/// back when it is refused.
///
/// Over a mapping of a page and eight chunks: a range that starts off a page boundary, and one
/// that runs past the mapping's end, are refused as `InvalidInput` with the mapping handed
/// back. Eight chunks from the second page are a UMEM of eight chunks that starts there and
/// issues each once. The raw form over a second mapping, which the case keeps mapped past the
/// UMEM, makes the same. A share of a mapping (a counted handle that is
/// [`Mapped`]) is taken as the mapping is: the UMEM holds its share and the
/// caller keeps the block, at the same address, and has it alone again when the UMEM is dropped,
/// to lay a second one over. A process without `CAP_NET_RAW` is refused either with
/// `PermissionDenied`, the mapping handed back, which the case passes.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "the raw form is an `unsafe fn`: the case upholds its contract, as its SAFETY comment says")]
pub fn xdp_umem_over_takes_the_mapping<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("xdp_umem_over_takes_the_mapping", w.clock());
    let page = w.os().page_size().get();
    let map = case.setup(MMAP, w.os().mmap_anon(page + 8 * 4096, Prot::READ_WRITE, MapFlags::PRIVATE))?;
    let at = map.as_ptr();
    let map = handed_back::<W>(&case, at, "a range that starts off a page boundary", w.net().xdp_umem_over(map, 1, &EIGHT))?;
    let map = handed_back::<W>(&case, at, "a range that runs past the mapping", w.net().xdp_umem_over(map, 2 * page, &EIGHT))?;
    match w.net().xdp_umem_over(map, page, &EIGHT) {
        Ok(umem) => is_eight::<W>(&case, OVER, &umem, at.wrapping_add(page))?,
        Err(back) => {
            let kind = back.error.kind();
            case.ensure(kind == ErrorKind::PermissionDenied && back.value.as_ptr() == at, OVER, || {
                format!(
                    "answered {:?} and handed back the mapping at {:p}, where a UMEM is made, or refused with `PermissionDenied` and the mapping at {at:p}",
                    back.error,
                    back.value.as_ptr()
                )
            })?;
        }
    }
    let kept = case.setup(MMAP, w.os().mmap_anon(8 * 4096, Prot::READ_WRITE, MapFlags::PRIVATE))?;
    let Some(base) = NonNull::new(kept.as_ptr()) else {
        return Err(case.breach(MMAP, "answered a mapping at the null address"));
    };
    // SAFETY: `[base, base + 8 * 4096)` is `kept`, mapped readable and writable, which lives
    // past the UMEM made here; nothing reads or writes it but through that UMEM's frames, and
    // no other UMEM is over it.
    let raw: io::Result<XdpUmemOf<W>> = unsafe { w.net().xdp_umem_over_raw(base, &EIGHT) };
    match case.served(OVER_RAW, raw)? {
        Ok(umem) => is_eight::<W>(&case, OVER_RAW, &umem, base.as_ptr())?,
        Err(e) => case.ensure(e.kind() == ErrorKind::PermissionDenied, OVER_RAW, || {
            format!("answered {e:?}, where a UMEM is made, or refused with `PermissionDenied` for want of `CAP_NET_RAW`")
        })?,
    }
    drop(kept);
    shared::<W>(&case, w)
}
