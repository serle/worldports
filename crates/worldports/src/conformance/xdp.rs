//! `AF_XDP`: the cases any world can run, and the cases that need a link the caller gives.
//!
//! An `AF_XDP` socket needs `CAP_NET_RAW`, so the cases that take only the world pass on a
//! process without it by checking that the refusal is the catalogued one. The cases that move
//! frames take an [`XdpLink`]: two ends of a link the caller owns, and the caller's way to steer
//! a queue's frames to a socket, which is the work of a crate that loads XDP programs.

use core::{any::Any, fmt, time::Duration};
use std::{
    format,
    io::{self, ErrorKind},
    vec::Vec,
};

use super::{
    Breach,
    case::{Case, SOON},
    net::loopback,
};
use crate::{Clock, Frame, Frames, Net, Outgoing, Received, World, XdpBind, XdpChunkSize, XdpRx, XdpRxOf, XdpTx, XdpTxOf, XdpUmem, XdpUmemConfig, XdpUmemOf};

const UMEM: &str = "net.xdp_umem";
const BIND: &str = "net.xdp_bind";
const KICK_TX: &str = "net.xdp_kick_tx";
const KICK_RX: &str = "net.xdp_kick_rx";
const STATISTICS: &str = "net.xdp_statistics";
const OPTIONS: &str = "net.xdp_options";

/// `ENODEV`, `EBUSY` and `ENETDOWN`, Linux's numbers.
const ENODEV: i32 = 19;
const EBUSY: i32 = 16;
const ENETDOWN: i32 = 100;

/// The chunks of a case's UMEM, and the most a container of a case holds.
const CHUNKS: usize = 64;
/// [`CHUNKS`], as a UMEM counts them.
const CHUNK_COUNT: u32 = 64;
/// The frames a case sends at once.
const BURST: usize = 16;
/// The ethertype of a case's frames: the first of the two reserved for local experiments.
const ETHERTYPE: [u8; 2] = [0x88, 0xb5];
/// The bytes of a frame before its pattern: the Ethernet header and the frame's number.
pub(super) const HEADER: usize = 15;

/// Two ends of a link, and the caller's hold on them: what the cases that move frames are given
/// ([`Served::xdp_link`](super::Served::xdp_link)).
///
/// The cases bind queue 0 of each end in copy mode, send from one end and receive on the
/// other. Nothing else may send on the link while a case runs.
#[derive(Clone, Copy)]
pub struct XdpLink<'a> {
    /// The index of one end of the link.
    pub ifindex: u32,
    /// The index of the other end.
    pub peer: u32,
    /// Steers the frames that arrive on a queue of an interface (its index, the queue) to the
    /// socket whose receive half is given, from when it returns until the caller ends it: with
    /// the kernel, an XDP program attached to the interface and the socket in its map. The half
    /// is the world's own type ([`XdpRxOf`]), which the caller knows and downcasts to.
    pub steer: &'a dyn Fn(u32, u32, &dyn Any) -> io::Result<()>,
    /// Brings an interface (its index) up, or down.
    pub set_up: &'a dyn Fn(u32, bool) -> io::Result<()>,
}

impl fmt::Debug for XdpLink<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XdpLink").field("ifindex", &self.ifindex).field("peer", &self.peer).finish_non_exhaustive()
    }
}

/// The UMEM of a case that takes only the world: `None` for a process the world refuses
/// `AF_XDP` to, which must be with `PermissionDenied`.
fn umem_or_refused<W: World>(case: &Case<W::Clock>, w: &W) -> Result<Option<XdpUmemOf<W>>, Breach> {
    let cfg = XdpUmemConfig {
        chunks: 8,
        chunk_size: XdpChunkSize::K2,
        ..XdpUmemConfig::default()
    };
    match case.served(UMEM, w.net().xdp_umem(&cfg))? {
        Ok(umem) => Ok(Some(umem)),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Ok(None),
        Err(e) => Err(case.breach(
            UMEM,
            format!("answered {e:?}, where a UMEM of 8 chunks is made, or refused with `PermissionDenied` for want of `CAP_NET_RAW`"),
        )),
    }
}

/// Checks that a UMEM hands out each chunk's token once, and that a chunk's bytes are reached
/// through its token.
///
/// A UMEM of 8 chunks of 2048 bytes says so, has a mapping of that length, and issues 8 tokens
/// with 8 different addresses, then none. Bytes written through a token are read back through
/// it, and a chunk's bytes do not reach into the next chunk. A process without `CAP_NET_RAW` is
/// refused the UMEM with `PermissionDenied`, which the case passes.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_umem_issues_once<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("xdp_umem_issues_once", w.clock());
    let Some(umem) = umem_or_refused(&case, w)? else { return Ok(()) };
    case.ensure(umem.chunks() == 8 && umem.chunk_size() == 2048 && umem.len() == 8 * 2048 && !umem.as_ptr().is_null(), UMEM, || {
        format!(
            "made {} chunks of {} bytes in {} bytes, where 8 of 2048 in 16384 were asked for",
            umem.chunks(),
            umem.chunk_size(),
            umem.len()
        )
    })?;
    let mut frames = Frames::<16>::new(&umem);
    let (first, again) = (umem.issue(&mut frames), umem.issue(&mut frames));
    case.ensure(first == 8 && again == 0 && frames.len() == 8, UMEM, || {
        format!("issued {first} chunks, then {again}, where a UMEM of 8 issues 8, once")
    })?;
    let mut held: Vec<Frame> = core::iter::from_fn(|| frames.pop()).collect();
    let mut addrs: Vec<u64> = held.iter().map(Frame::addr).collect();
    addrs.sort_unstable();
    let apart = addrs.iter().zip(0u64..).all(|(addr, i)| *addr == i * 2048);
    case.ensure(apart && held.iter().all(|f| f.tag() == umem.tag().get()), UMEM, || {
        format!("issued the chunks at {addrs:x?}, where 8 chunks of 2048 bytes start 2048 apart from 0")
    })?;
    for (frame, fill) in held.iter_mut().zip(1u8..) {
        umem.bytes_mut(frame).fill(fill);
    }
    let kept = held
        .iter()
        .zip(1u8..)
        .all(|(frame, fill)| umem.bytes(frame).len() == 2048 && umem.bytes(frame).iter().all(|b| *b == fill));
    case.ensure(kept, UMEM, || "a chunk's bytes, written through its token, read back changed: a chunk reaches into another".into())
}

/// Checks that the two reads of an `AF_XDP` socket refuse a socket of another family, a UDP
/// socket, with an error and not with numbers.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_reads_need_xdp_socket<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("xdp_reads_need_xdp_socket", w.clock()), w.net());
    let s = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let statistics = case.served(STATISTICS, net.xdp_statistics(&s))?;
    case.ensure(statistics.is_err(), STATISTICS, || format!("answered {statistics:?} for a UDP socket"))?;
    let options = case.served(OPTIONS, net.xdp_options(&s))?;
    case.ensure(options.is_err(), OPTIONS, || format!("answered {options:?} for a UDP socket"))
}

/// A case's two sockets on one UMEM: `a` on the link's `ifindex`, bound first, and `b` on its
/// `peer`, sharing the UMEM, with every chunk's token in `spare`.
struct Pair<W: World> {
    umem: XdpUmemOf<W>,
    a: (XdpRxOf<W>, XdpTxOf<W>),
    b: (XdpRxOf<W>, XdpTxOf<W>),
    spare: Frames<CHUNKS>,
}

/// Binds on `umem`, trying again while the queue is busy with the socket of the case before.
pub(super) fn bind<W: World>(case: &Case<W::Clock>, w: &W, umem: &XdpUmemOf<W>, bind: &XdpBind) -> Result<(XdpRxOf<W>, XdpTxOf<W>), Breach> {
    let deadline = case.after(SOON);
    loop {
        match case.served(BIND, w.net().xdp_bind(umem, bind))? {
            Err(e) if e.raw_os_error() == Some(EBUSY) && case.clock.now() < deadline => case.clock.sleep_by(case.after(Duration::from_millis(2))),
            answer => return case.setup(BIND, answer),
        }
    }
}

/// Makes a case's pair, with rings of `rings` entries, and steers the link's two ends to it.
fn pair<W: World>(case: &Case<W::Clock>, w: &W, link: &XdpLink<'_>, rings: u32) -> Result<Pair<W>, Breach> {
    let cfg = XdpUmemConfig {
        chunks: CHUNK_COUNT,
        chunk_size: XdpChunkSize::K2,
        ..XdpUmemConfig::default()
    };
    let umem = case.setup(UMEM, w.net().xdp_umem(&cfg))?;
    let sized = |ifindex| XdpBind {
        rx: rings,
        tx: rings,
        fill: rings,
        completion: rings,
        ..XdpBind::new(ifindex, 0)
    };
    let a = bind(case, w, &umem, &sized(link.ifindex))?;
    let b = bind(case, w, &umem, &sized(link.peer))?;
    case.setup(BIND, (link.steer)(link.ifindex, 0, &a.0))?;
    case.setup(BIND, (link.steer)(link.peer, 0, &b.0))?;
    let mut spare = Frames::new(&umem);
    let issued = umem.issue(&mut spare);
    case.ensure(issued == CHUNKS, UMEM, || format!("issued {issued} chunks of {CHUNKS}"))?;
    let copies = !a.0.zero_copy() && !a.1.zero_copy() && !b.0.zero_copy() && a.0.need_wakeup() && a.1.tag() == umem.tag() && b.0.tag() == umem.tag();
    case.ensure(copies, BIND, || "a socket bound in copy mode with need-wakeup, on the UMEM, says otherwise".into())?;
    Ok(Pair { umem, a, b, spare })
}

/// The byte at `at` of frame `n`'s pattern.
#[expect(clippy::cast_possible_truncation, reason = "a pattern byte: the low 8 bits")]
pub(super) const fn pattern(n: u8, at: usize) -> u8 {
    (at as u8).wrapping_mul(31).wrapping_add(n).wrapping_mul(7) ^ (at >> 8) as u8
}

/// Writes frame `n`, of `len` bytes, into `bytes`: a broadcast Ethernet header of the cases'
/// ethertype, the number, then the pattern.
pub(super) fn write_frame(bytes: &mut [u8], n: u8, len: usize) {
    for (at, byte) in bytes.iter_mut().enumerate().take(len) {
        *byte = match at {
            0..6 => 0xff,
            6 => 0x02,
            7..12 => 0,
            12 => ETHERTYPE[0],
            13 => ETHERTYPE[1],
            14 => n,
            _ => pattern(n, at),
        };
    }
}

/// The length of frame `n`: from the shortest Ethernet frame to the longest a 1500-byte MTU
/// carries.
pub(super) const fn frame_len(n: u8) -> usize {
    60 + (n as usize * 97) % 1455
}

/// Returns the number of the case's frame in `bytes`, or `None` for a frame that is not one of
/// the cases' (another ethertype).
pub(super) fn frame_number(bytes: &[u8]) -> Option<u8> {
    (bytes.get(12..14) == Some(&ETHERTYPE)).then(|| bytes.get(14).copied()).flatten()
}

/// Sends the frames `numbers` from `tx`, taking their chunks from `spare`, and kicks.
fn send<W: World>(case: &Case<W::Clock>, w: &W, umem: &XdpUmemOf<W>, tx: &mut XdpTxOf<W>, spare: &mut Frames<CHUNKS>, numbers: core::ops::Range<u8>) -> Result<(), Breach> {
    let mut out = Outgoing::<BURST>::new(umem);
    for n in numbers {
        let Some(mut frame) = spare.pop() else {
            return Err(case.breach(UMEM, "the case ran out of chunks"));
        };
        let len = frame_len(n);
        write_frame(umem.bytes_mut(&mut frame), n, len);
        if out.push(frame, 0, u32::try_from(len).unwrap_or(u32::MAX)).is_err() {
            return Err(case.breach(KICK_TX, "the case sent more frames than a burst holds"));
        }
    }
    let (queued, sent) = (out.len(), tx.transmit(&mut out));
    case.ensure(sent == queued && out.is_empty(), KICK_TX, || format!("the tx ring took {sent} of {queued} frames, with room for all"))?;
    kick_tx(case, w, tx)
}

/// Kicks `tx` if it asks for it; "not all yet" is no error.
pub(super) fn kick_tx<W: World>(case: &Case<W::Clock>, w: &W, tx: &XdpTxOf<W>) -> Result<(), Breach> {
    if tx.needs_kick() {
        case.setup(KICK_TX, w.net().xdp_kick_tx(tx))?;
    }
    Ok(())
}

/// Receives on `rx` until `want` of the cases' frames arrived, checking every byte of each;
/// returns their numbers in order of arrival and their chunks to `spare`.
fn receive<W: World>(case: &Case<W::Clock>, w: &W, umem: &XdpUmemOf<W>, rx: &mut XdpRxOf<W>, spare: &mut Frames<CHUNKS>, want: usize) -> Result<Vec<u8>, Breach> {
    let (mut got, mut numbers, deadline) = (Received::<BURST>::new(umem), Vec::new(), case.after(SOON));
    while numbers.len() < want {
        if rx.needs_kick() {
            case.setup(KICK_RX, w.net().xdp_kick_rx(rx))?;
        }
        if rx.receive(&mut got) == 0 {
            case.ensure(case.clock.now() < deadline, KICK_RX, || format!("{} of {want} frames arrived in {SOON:?}", numbers.len()))?;
            case.clock.sleep_by(case.after(Duration::from_micros(200)));
        }
        for frame in got.drain() {
            let bytes = frame.bytes(umem);
            if let Some(n) = frame_number(bytes) {
                let whole = bytes.len() == frame_len(n) && bytes.iter().enumerate().skip(HEADER).all(|(at, byte)| *byte == pattern(n, at));
                case.ensure(whole && bytes.starts_with(&[0xff; 6]), KICK_RX, || {
                    format!("frame {n} arrived as {} bytes, changed, where {} were sent", bytes.len(), frame_len(n))
                })?;
                numbers.push(n);
            }
            if spare.push(frame.into_frame()).is_err() {
                return Err(case.breach(KICK_RX, "more chunks came back than the UMEM has"));
            }
        }
    }
    Ok(numbers)
}

/// Takes back `want` chunks of sent frames from `tx` into `spare`.
fn complete<W: World>(case: &Case<W::Clock>, w: &W, tx: &mut XdpTxOf<W>, spare: &mut Frames<CHUNKS>, want: usize) -> Result<(), Breach> {
    let (mut back, deadline) = (0, case.after(SOON));
    while back < want {
        let n = tx.complete(spare);
        back += n;
        if n == 0 {
            case.ensure(case.clock.now() < deadline, KICK_TX, || format!("{back} of {want} sent chunks came back in {SOON:?}"))?;
            kick_tx(case, w, tx)?;
            case.clock.sleep_by(case.after(Duration::from_micros(200)));
        }
    }
    case.ensure(back == want, KICK_TX, || format!("{back} chunks came back for {want} frames sent"))
}

/// Gives `rx` `n` chunks of `spare` to receive into.
fn fill<W: World>(case: &Case<W::Clock>, umem: &XdpUmemOf<W>, rx: &mut XdpRxOf<W>, spare: &mut Frames<CHUNKS>, n: usize) -> Result<(), Breach> {
    let mut give = Frames::<BURST>::new(umem);
    for _ in 0..n {
        if let Some(frame) = spare.pop() {
            let _ = give.push(frame);
        }
    }
    let given = rx.fill(&mut give);
    case.ensure(given == n && give.is_empty(), BIND, || format!("the fill ring took {given} of {n} chunks, with room for all"))
}

/// Checks that frames sent from one socket arrive on the other with every byte as sent.
///
/// 16 frames of 60 to 1500 bytes leave the socket on the link's `peer` and arrive on the one on
/// its `ifindex`, each once, in order, with its length and every byte unchanged; each chunk
/// sent comes back as a completion, and the socket that received counts no drop.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_round_trip<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let case = Case::new("xdp_round_trip", w.clock());
    let mut p = pair(&case, w, link, 64)?;
    fill::<W>(&case, &p.umem, &mut p.a.0, &mut p.spare, BURST)?;
    send(&case, w, &p.umem, &mut p.b.1, &mut p.spare, 0..16)?;
    let numbers = receive(&case, w, &p.umem, &mut p.a.0, &mut p.spare, BURST)?;
    case.ensure(numbers.iter().copied().eq(0..16), KICK_RX, || {
        format!("the frames arrived as {numbers:?}, where 0 to 15 were sent in order")
    })?;
    complete(&case, w, &mut p.b.1, &mut p.spare, BURST)?;
    let stats = case.setup(STATISTICS, w.net().xdp_statistics(&p.a.0))?;
    case.ensure(stats.rx_dropped == 0 && stats.rx_ring_full == 0 && stats.rx_invalid_descs == 0, STATISTICS, || {
        format!("counted {stats:?} after a run with no drop")
    })?;
    let options = case.setup(OPTIONS, w.net().xdp_options(&p.a.1))?;
    case.ensure(!options.zero_copy, OPTIONS, || "says zero-copy for a socket bound in copy mode".into())
}

/// Checks that a frame the socket has no chunk for is dropped and counted.
///
/// With nothing on its fill ring, a socket receives nothing of a frame sent to it, and its
/// statistics count it: as a dropped frame in copy mode, and in zero-copy, where the card
/// itself has nowhere to receive, as an empty fill ring. The sender's chunk still comes back.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_drop_counted<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let case = Case::new("xdp_drop_counted", w.clock());
    let mut p = pair(&case, w, link, 64)?;
    send(&case, w, &p.umem, &mut p.b.1, &mut p.spare, 0..1)?;
    complete(&case, w, &mut p.b.1, &mut p.spare, 1)?;
    let deadline = case.after(SOON);
    loop {
        let stats = case.setup(STATISTICS, w.net().xdp_statistics(&p.a.0))?;
        if stats.rx_dropped >= 1 || stats.rx_fill_ring_empty_descs >= 1 {
            break;
        }
        case.ensure(case.clock.now() < deadline, STATISTICS, || {
            format!("counted {stats:?} after a frame arrived with the fill ring empty, where it is dropped")
        })?;
        case.clock.sleep_by(case.after(Duration::from_micros(200)));
    }
    let mut got = Received::<BURST>::new(&p.umem);
    let n = p.a.0.receive(&mut got);
    case.ensure(n == 0, KICK_RX, || format!("received {n} frames with no chunk to receive into"))
}

/// Checks that two sockets on one UMEM, on two interfaces, exchange frames in both directions
/// and that every chunk comes back to the program.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_shared_umem<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let case = Case::new("xdp_shared_umem", w.clock());
    let mut p = pair(&case, w, link, 64)?;
    fill::<W>(&case, &p.umem, &mut p.a.0, &mut p.spare, 8)?;
    fill::<W>(&case, &p.umem, &mut p.b.0, &mut p.spare, 8)?;
    send(&case, w, &p.umem, &mut p.b.1, &mut p.spare, 0..8)?;
    send(&case, w, &p.umem, &mut p.a.1, &mut p.spare, 8..16)?;
    let on_a = receive(&case, w, &p.umem, &mut p.a.0, &mut p.spare, 8)?;
    let on_b = receive(&case, w, &p.umem, &mut p.b.0, &mut p.spare, 8)?;
    case.ensure(on_a.iter().copied().eq(0..8) && on_b.iter().copied().eq(8..16), KICK_RX, || {
        format!("the two sockets received {on_a:?} and {on_b:?}, where each was sent the other's 8")
    })?;
    complete(&case, w, &mut p.b.1, &mut p.spare, 8)?;
    complete(&case, w, &mut p.a.1, &mut p.spare, 8)?;
    // 16 chunks carried frames out and came back as completions; 16 were filled, of which
    // each socket still holds none: all 16 came back with a frame.
    case.ensure(p.spare.len() == CHUNKS, UMEM, || format!("{} of {CHUNKS} chunks came back to the program", p.spare.len()))
}

/// Checks that a kick on a link that is down says so, and that frames move again once it is
/// up.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_link_down<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let case = Case::new("xdp_link_down", w.clock());
    let mut p = pair(&case, w, link, 64)?;
    case.setup(KICK_TX, (link.set_up)(link.peer, false))?;
    let down = case.served(KICK_TX, w.net().xdp_kick_tx(&p.b.1));
    let up = case.setup(KICK_TX, (link.set_up)(link.peer, true));
    let down = down?;
    up?;
    let code = down.as_ref().err().and_then(io::Error::raw_os_error);
    case.ensure(code == Some(ENETDOWN), KICK_TX, || {
        format!("answered {down:?} on an interface that is down, where the kick is `ENETDOWN`")
    })?;
    fill::<W>(&case, &p.umem, &mut p.a.0, &mut p.spare, 4)?;
    // The link's carrier comes back a moment after the interface: a kick says `ENETDOWN` until
    // then, and the frame stays on the tx ring.
    let deadline = case.after(SOON);
    let mut out = Outgoing::<1>::new(&p.umem);
    let Some(mut frame) = p.spare.pop() else {
        return Err(case.breach(UMEM, "the case ran out of chunks"));
    };
    write_frame(p.umem.bytes_mut(&mut frame), 0, frame_len(0));
    let _ = out.push(frame, 0, 60);
    let queued = p.b.1.transmit(&mut out);
    case.ensure(queued == 1, KICK_TX, || "the tx ring took no frame".into())?;
    loop {
        match case.served(KICK_TX, w.net().xdp_kick_tx(&p.b.1))? {
            Err(e) if e.raw_os_error() == Some(ENETDOWN) && case.clock.now() < deadline => case.clock.sleep_by(case.after(Duration::from_millis(1))),
            answer => break case.setup(KICK_TX, answer).map(drop)?,
        }
    }
    let numbers = receive(&case, w, &p.umem, &mut p.a.0, &mut p.spare, 1)?;
    case.ensure(numbers == [0], KICK_RX, || format!("received {numbers:?} once the link was up again, where frame 0 was sent"))
}

/// Checks the bursts at a ring's edges.
///
/// A full fill ring takes no more and leaves the rest with the caller, and empty rx and
/// completion rings give nothing. A bind to an interface that does not exist is `ENODEV`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_fill_ring_full<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let case = Case::new("xdp_fill_ring_full", w.clock());
    let lone = case.setup(UMEM, w.net().xdp_umem(&XdpUmemConfig::default()))?;
    let none = case.served(BIND, w.net().xdp_bind(&lone, &XdpBind::new(u32::MAX, 0)))?;
    let code = none.as_ref().err().and_then(io::Error::raw_os_error);
    case.ensure(code == Some(ENODEV), BIND, || {
        format!("answered {:?} for interface {}, where no such interface is `ENODEV`", none.as_ref().map(drop), u32::MAX)
    })?;
    let mut p = pair(&case, w, link, 4)?;
    let mut give = Frames::<8>::new(&p.umem);
    for _ in 0..6 {
        if let Some(frame) = p.spare.pop() {
            let _ = give.push(frame);
        }
    }
    let (first, second) = (p.a.0.fill(&mut give), p.a.0.fill(&mut give));
    case.ensure(first == 4 && second == 0 && give.len() == 2, BIND, || {
        format!("a fill ring of 4 took {first} of 6 chunks, then {second}, and left {} with the caller", give.len())
    })?;
    let (mut got, mut back) = (Received::<BURST>::new(&p.umem), Frames::<8>::new(&p.umem));
    let (received, completed) = (p.a.0.receive(&mut got), p.a.1.complete(&mut back));
    case.ensure(received == 0 && completed == 0, KICK_RX, || {
        format!("received {received} frames and {completed} completions on a socket nothing was sent to or from")
    })
}

/// The cases that take a link, as the list runs them.
macro_rules! listed {
    ($($listed:ident => $case:ident),*) => {$(
        pub(super) fn $listed<W: World>(w: &W, link: XdpLink<'_>) -> Result<(), Breach> {
            $case(w, &link)
        }
    )*};
}

listed!(xdp_round_trip_listed => xdp_round_trip, xdp_drop_counted_listed => xdp_drop_counted, xdp_shared_umem_listed => xdp_shared_umem,
    xdp_link_down_listed => xdp_link_down, xdp_fill_ring_full_listed => xdp_fill_ring_full);
