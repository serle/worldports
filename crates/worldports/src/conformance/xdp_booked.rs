//! `AF_XDP` over booked parts: a poster mints each part's frame, posts it, and finds the part
//! again from the address of the frame the kernel hands back.

use core::time::Duration;
use std::{format, vec::Vec};

use super::{
    Booking, BookingLedger, Breach,
    case::{Case, SOON},
    xdp::{self, HEADER, XdpLink, frame_len, frame_number, kick_tx, pattern, write_frame},
};
use crate::{Booked, Clock, Frame, Frames, Net, Outgoing, Received, World, XdpBind, XdpBuffer, XdpChunkSize, XdpRx, XdpTx, XdpUmem, XdpUmemConfig};

const UMEM: &str = "net.xdp_umem";
const BIND: &str = "net.xdp_bind";
const KICK_RX: &str = "net.xdp_kick_rx";
const KICK_TX: &str = "net.xdp_kick_tx";

/// The chunks of the case's UMEM, the parts it posts to the fill ring, and the frames it sends.
const CHUNKS: u32 = 16;
const FILLED: usize = 8;
const SENT: usize = 4;

/// A part of the case's UMEM: one chunk, and the booking that counts its posts.
#[derive(Debug)]
struct ChunkPart {
    booking: Booking,
    addr: u64,
    tag: u16,
}

// SAFETY: the booking's own marks.
#[expect(unsafe_code, reason = "a test part implementing the posting seam")]
unsafe impl Booked for ChunkPart {
    fn mark_posted(&mut self) {
        self.booking.mark_posted();
    }
    fn unpost(&mut self) {
        self.booking.unpost();
    }
}

// SAFETY: `addr` is the first byte of a chunk of the UMEM tagged `tag`, one part per chunk, taken
// out of the UMEM's account before the parts were made, so the UMEM never issues it.
#[expect(unsafe_code, reason = "a test part implementing the posting seam")]
unsafe impl XdpBuffer for ChunkPart {
    fn xdp_addr(&self) -> u64 {
        self.addr
    }
    fn xdp_tag(&self) -> u16 {
        self.tag
    }
}

/// Marks `part` posted and mints its frame.
#[expect(unsafe_code, reason = "a frame minted once per post, from a part the case owns")]
fn posted(part: &mut ChunkPart, umem: &impl XdpUmem) -> Frame {
    part.mark_posted();
    // SAFETY: the part was not posted (the mark above panics otherwise), so no frame of it
    // exists: each frame given up by the kernel's answer is given up again for its address.
    unsafe { Frame::from_booked(part, umem) }
}

/// Hands back the part at `addr` on the kernel's word, from the parts still out.
fn handed_back<C: Clock>(case: &Case<C>, parts: &mut [Option<ChunkPart>], chunk: u64, frame: Frame, call: &'static str) -> Result<(), Breach> {
    let addr = frame.into_addr();
    let at = usize::try_from(addr / chunk).unwrap_or(usize::MAX);
    match parts.get_mut(at).and_then(Option::take) {
        Some(part) if part.booking.is_posted() => {
            part.booking.hand_back();
            Ok(())
        }
        _ => Err(case.breach(call, format!("handed back chunk {addr}, which no posted part stands for"))),
    }
}

/// Checks that parts a memory layer booked travel the rings as frames and come back to their
/// parts.
///
/// Sixteen parts stand for the sixteen chunks of a UMEM, taken out of its account first, so it
/// issues none of them. Eight
/// are posted to the fill ring of the socket on the link's `ifindex`; four are written and sent
/// from the socket on its `peer`. Each of the four arrives on the first socket with its length and
/// every byte, in a chunk one of the eight parts stands for, and each sent chunk comes back as a
/// completion for its own part. Every part the kernel handed back is handed back once; the four
/// fill parts never used are left posted, and counted as abandoned when the case ends.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "bookings made for the case's own chunks, posted only by the case")]
pub fn xdp_booked_parts<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let (case, net) = (Case::new("xdp_booked_parts", w.clock()), w.net());
    let cfg = XdpUmemConfig {
        chunks: CHUNKS,
        chunk_size: XdpChunkSize::K2,
        ..XdpUmemConfig::default()
    };
    let umem = case.setup(UMEM, net.xdp_umem(&cfg))?;
    let sized = |ifindex| XdpBind {
        rx: 16,
        tx: 16,
        fill: 16,
        completion: 16,
        ..XdpBind::new(ifindex, 0)
    };
    let mut a = xdp::bind(&case, w, &umem, &sized(link.ifindex))?;
    let mut b = xdp::bind(&case, w, &umem, &sized(link.peer))?;
    case.setup(BIND, (link.steer)(link.ifindex, 0, &a.0))?;
    case.setup(BIND, (link.steer)(link.peer, 0, &b.0))?;
    let chunk = u64::from(umem.chunk_size());
    let booked = umem.take_unissued(CHUNKS);
    case.ensure(booked == (0..CHUNKS), UMEM, || format!("took {booked:?} of a new UMEM's {CHUNKS} chunks"))?;
    let ledger = BookingLedger::default();
    let mut parts: Vec<Option<ChunkPart>> = (0..u64::from(CHUNKS))
        .map(|i| {
            // SAFETY: the booking stands for chunk `i`, posted only by this case, whose frames
            // carry the promise.
            let booking = unsafe { Booking::on(&ledger, 2048) };
            Some(ChunkPart {
                booking,
                addr: i * chunk,
                tag: umem.tag().get(),
            })
        })
        .collect();
    let mut give = Frames::<16>::new(&umem);
    for part in parts.iter_mut().take(FILLED).flatten() {
        let _ = give.push(posted(part, &umem));
    }
    let given = a.0.fill(&mut give);
    case.ensure(given == FILLED && give.is_empty(), BIND, || format!("the fill ring took {given} of {FILLED} parts' frames"))?;
    let mut out = Outgoing::<16>::new(&umem);
    for (n, part) in (0u8..).zip(parts.iter_mut().skip(FILLED).take(SENT).flatten()) {
        let mut frame = posted(part, &umem);
        let len = frame_len(n);
        write_frame(umem.bytes_mut(&mut frame), n, len);
        if out.push(frame, 0, u32::try_from(len).unwrap_or(u32::MAX)).is_err() {
            return Err(case.breach(KICK_TX, "the case sent more frames than a burst holds"));
        }
    }
    let sent = b.1.transmit(&mut out);
    case.ensure(sent == SENT && out.is_empty(), KICK_TX, || format!("the tx ring took {sent} of {SENT} parts' frames"))?;
    kick_tx(&case, w, &b.1)?;
    let (mut got, mut arrived, deadline) = (Received::<16>::new(&umem), 0, case.after(SOON));
    while arrived < SENT {
        if a.0.needs_kick() {
            case.setup(KICK_RX, net.xdp_kick_rx(&a.0))?;
        }
        if a.0.receive(&mut got) == 0 {
            case.ensure(case.clock.now() < deadline, KICK_RX, || format!("{arrived} of {SENT} frames arrived in {SOON:?}"))?;
            case.clock.sleep_by(case.after(Duration::from_micros(200)));
        }
        while let Some(frame) = got.pop() {
            let bytes = frame.bytes(&umem);
            if let Some(n) = frame_number(bytes) {
                let whole = bytes.len() == frame_len(n) && bytes.iter().enumerate().skip(HEADER).all(|(at, byte)| *byte == pattern(n, at));
                case.ensure(whole, KICK_RX, || format!("frame {n} arrived as {} bytes, changed, where {} were sent", bytes.len(), frame_len(n)))?;
                arrived += 1;
            }
            handed_back(&case, &mut parts, chunk, frame.into_frame(), KICK_RX)?;
        }
    }
    let (mut back, mut done, deadline) = (Frames::<16>::new(&umem), 0, case.after(SOON));
    while done < SENT {
        if b.1.complete(&mut back) == 0 {
            case.ensure(case.clock.now() < deadline, KICK_TX, || format!("{done} of {SENT} sent parts came back in {SOON:?}"))?;
            kick_tx(&case, w, &b.1)?;
            case.clock.sleep_by(case.after(Duration::from_micros(200)));
        }
        while let Some(frame) = back.pop() {
            handed_back(&case, &mut parts, chunk, frame, KICK_TX)?;
            done += 1;
        }
    }
    drop((a, b, parts));
    let counts = (ledger.posted(), ledger.handed_back(), ledger.abandoned());
    case.ensure(counts == (FILLED + SENT, 2 * SENT, FILLED - SENT), KICK_RX, || {
        format!("posted, handed back and abandoned {counts:?}, not {:?}", (FILLED + SENT, 2 * SENT, FILLED - SENT))
    })
}

/// The case that takes a link, as the list runs it.
pub(super) fn xdp_booked_parts_listed<W: World>(w: &W, link: XdpLink<'_>) -> Result<(), Breach> {
    xdp_booked_parts(w, &link)
}
