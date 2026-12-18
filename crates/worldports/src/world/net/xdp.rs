//! `AF_XDP` sockets: the values `Net`'s `xdp_*` calls pass, and the traits of what they hand out,
//! a UMEM and the two halves of a socket.
//!
//! The system calls (making a UMEM, binding a socket, a kick, a read) are calls of
//! [`Net`](crate::Net). The data path is none: a burst moves chunks between the program and the
//! kernel through a ring in memory both share, and is a method of the half that holds the ring.

use core::{
    fmt,
    ops::Range,
    sync::atomic::{AtomicU32, Ordering},
};
use std::io;

use super::xdp_frames::{Frames, Outgoing, Received, foreign};
use crate::world::{PageSize, stand_in::Never};

/// A UMEM's tag: a number no other UMEM of the process has, which every token and container of
/// its chunks carries, so a token is never taken for another UMEM's chunk.
///
/// Only [`XdpTag::next`] makes one, from one counter for the whole process, so every
/// implementation of [`XdpUmem`] (the host's, a simulated one, a test double) draws from the same
/// numbers and no two UMEMs share one. A tag is never reused.
///
/// ```
/// use worldports::XdpTag;
///
/// let (a, b) = (XdpTag::next()?, XdpTag::next()?);
/// assert_ne!(a, b);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct XdpTag(u16);

/// Linux's `ENOMEM`: no tag is left.
const ENOMEM: i32 = 12;

/// The next tag to hand out; past `u16::MAX`, none is left.
static NEXT_TAG: AtomicU32 = AtomicU32::new(0);

impl XdpTag {
    /// Draws a tag no UMEM of the process has had.
    ///
    /// # Errors
    ///
    /// `OutOfMemory` (`ENOMEM`) once the process has drawn 65,536 tags.
    pub fn next() -> io::Result<Self> {
        let n = NEXT_TAG
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| u16::try_from(n).is_ok().then_some(n + 1))
            .map_err(|_| io::Error::from_raw_os_error(ENOMEM))?;
        u16::try_from(n).map(Self).map_err(|_| io::Error::from_raw_os_error(ENOMEM))
    }

    /// Returns the tag's number, as a token and a container carry it.
    #[inline]
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl fmt::Display for XdpTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// The size of each chunk of a UMEM: one frame fits in one chunk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum XdpChunkSize {
    /// 2048 bytes: twice the chunks in the same memory, for frames up to the usual 1500-byte MTU.
    K2,
    /// 4096 bytes, a page.
    #[default]
    K4,
}

impl XdpChunkSize {
    /// Returns the size in bytes.
    #[inline]
    #[must_use]
    pub const fn bytes(self) -> u32 {
        match self {
            Self::K2 => 2048,
            Self::K4 => 4096,
        }
    }
}

/// What a UMEM is made of: [`Net::xdp_umem`](crate::Net::xdp_umem) maps `chunks` chunks of
/// `chunk_size` bytes and registers them with the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XdpUmemConfig {
    /// How many chunks: the most frames that can be anywhere (with the program, in a ring, with
    /// the kernel) at once.
    pub chunks: u32,
    /// Each chunk's size.
    pub chunk_size: XdpChunkSize,
    /// Bytes the kernel leaves free before a received frame, beyond its own 256 in native mode,
    /// for a header the program will put in front.
    pub headroom: u32,
    /// The pages the memory is mapped in. Huge pages come from the machine's pool, which may be
    /// empty: the call then answers `ENOMEM`.
    pub pages: PageSize,
}

impl Default for XdpUmemConfig {
    /// 4096 chunks of 4096 bytes (16 MiB) in base pages, with no headroom of the program's.
    fn default() -> Self {
        Self {
            chunks: 4096,
            chunk_size: XdpChunkSize::K4,
            headroom: 0,
            pages: PageSize::Base,
        }
    }
}

/// The mode a bind asks for. What the kernel granted is read back at the bind and reported by
/// [`XdpRx::zero_copy`] and [`XdpTx::zero_copy`]: it depends on the driver, so it is never
/// assumed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum XdpMode {
    /// The kernel copies each frame between its own buffer and a chunk (`XDP_COPY`): every
    /// driver has it.
    #[default]
    Copy,
    /// The card receives into the chunks and sends from them (`XDP_ZEROCOPY`), or the bind is
    /// refused with `EOPNOTSUPP`. A zero-copy socket moves frames only while an XDP program is
    /// attached to the interface in native mode: with none, the bind succeeds and every
    /// transmit kick then fails (`EINVAL` or `ENETDOWN`, by driver).
    ZeroCopy,
    /// Zero-copy where the driver has it, copy elsewhere (neither flag).
    DriversChoice,
}

/// Where and how a socket is bound: one queue of one interface, the sizes of its four rings,
/// and the mode asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct XdpBind {
    /// The interface's index ([`Net::if_nametoindex`](crate::Net::if_nametoindex)).
    pub ifindex: u32,
    /// The receive and transmit queue of the interface.
    pub queue: u32,
    /// The rx ring's entries, a power of two.
    pub rx: u32,
    /// The tx ring's entries, a power of two.
    pub tx: u32,
    /// The fill ring's entries, a power of two.
    pub fill: u32,
    /// The completion ring's entries, a power of two.
    pub completion: u32,
    /// The mode asked for.
    pub mode: XdpMode,
    /// Whether the kernel says when it needs a kick (`XDP_USE_NEED_WAKEUP`), so the program
    /// kicks only then. Without it a zero-copy driver spins on its own.
    pub need_wakeup: bool,
}

impl XdpBind {
    /// Returns a bind to `queue` of the interface `ifindex`: four rings of 2048 entries, copy
    /// mode, need-wakeup on.
    #[inline]
    #[must_use]
    pub const fn new(ifindex: u32, queue: u32) -> Self {
        Self {
            ifindex,
            queue,
            rx: 2048,
            tx: 2048,
            fill: 2048,
            completion: 2048,
            mode: XdpMode::Copy,
            need_wakeup: true,
        }
    }
}

/// The kernel's descriptor of one frame in the rx and tx rings (`struct xdp_desc`): where the
/// frame's bytes start in the UMEM, and how many they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct XdpDesc {
    /// The address of the frame's first byte: an offset from the start of the UMEM.
    pub addr: u64,
    /// The frame's length in bytes.
    pub len: u32,
    /// Option bits; 0 for a frame of one chunk.
    pub options: u32,
}

/// A socket's counters (`XDP_STATISTICS`): every drop an `AF_XDP` socket makes is silent, and
/// shows only here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct XdpStatistics {
    /// Frames the socket dropped on receive for another reason than a full rx ring: in copy
    /// mode, a frame that arrived with the fill ring empty is one.
    pub rx_dropped: u64,
    /// Fill-ring addresses the kernel refused.
    pub rx_invalid_descs: u64,
    /// Tx-ring descriptors the kernel refused: each still comes back as a completion.
    pub tx_invalid_descs: u64,
    /// Frames dropped because the rx ring was full.
    pub rx_ring_full: u64,
    /// Times the kernel found the fill ring empty when it needed a chunk to receive into. In
    /// copy mode that is once a frame, each also in `rx_dropped`. In zero-copy the driver asks
    /// when it restocks the card, so the count is not of frames, and the frames the card then
    /// loses are counted by the card alone.
    pub rx_fill_ring_empty_descs: u64,
    /// Times the kernel found the tx ring empty when asked to send.
    pub tx_ring_empty_descs: u64,
}

/// What a bound socket reports about itself (`XDP_OPTIONS`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct XdpOptions {
    /// Whether the socket runs in zero-copy mode.
    pub zero_copy: bool,
}

/// A UMEM, from [`Net::xdp_umem`](crate::Net::xdp_umem): memory the program lends to the
/// kernel, cut into chunks, one frame each.
///
/// It hands out each chunk's token once ([`issue`](Self::issue)), and it is the only way to a
/// chunk's bytes, with the chunk's [`Frame`](crate::Frame). Sockets bound on it do not borrow
/// it: dropping it first leaves them running on memory the kernel keeps, with tokens that name
/// nothing.
///
/// # Safety
///
/// The provided [`issue`](Self::issue) mints [`Frame`](crate::Frame)s from what the implementer
/// answers, and a `Frame` is the right to its chunk's bytes, so an implementer promises:
///
/// - [`tag`](Self::tag) was drawn with [`XdpTag::next`] for this UMEM alone, and never changes;
/// - [`chunk_size`](Self::chunk_size) is a power of two and never changes, and
///   `chunks() × chunk_size() ≤ len()`;
/// - [`take_unissued`](Self::take_unissued) answers only indices below [`chunks`](Self::chunks),
///   each at most once in the UMEM's life, and [`taken`](Self::taken) counts the indices it has
///   answered, exactly;
/// - [`bytes`](Self::bytes) and [`bytes_mut`](Self::bytes_mut) answer the frame's own chunk,
///   within [`as_ptr`](Self::as_ptr)'s memory;
/// - an implementation that overrides [`issue`](Self::issue) mints only as the provided one does.
///
/// A safe implementation is refused. The body below is also what an `unsafe impl` must not do:
/// it answers the same chunk on every call, which breaks the promise.
///
/// ```compile_fail,E0200
/// use std::ops::Range;
///
/// use worldports::{Frame, XdpTag, XdpUmem};
///
/// #[derive(Debug)]
/// struct Fake(XdpTag);
///
/// impl XdpUmem for Fake {
///     fn tag(&self) -> XdpTag { self.0 }
///     fn chunk_size(&self) -> u32 { 4096 }
///     fn chunks(&self) -> u32 { 1 }
///     fn as_ptr(&self) -> *mut u8 { core::ptr::null_mut() }
///     fn len(&self) -> usize { 4096 }
///     fn bytes<'a>(&'a self, _: &'a Frame) -> &'a [u8] { &[] }
///     fn bytes_mut<'a>(&'a self, _: &'a mut Frame) -> &'a mut [u8] { &mut [] }
///     fn take_unissued(&self, _: u32) -> Range<u32> { 0..1 } // the same chunk, every time
///     fn taken(&self) -> u32 { 1 }
/// }
/// ```
#[expect(unsafe_code, reason = "a contract: the provided methods mint the right to a chunk from the implementer's answers")]
pub unsafe trait XdpUmem: fmt::Debug {
    /// Returns the UMEM's tag: a number no other UMEM of the process has, which every token and
    /// container of its chunks carries.
    fn tag(&self) -> XdpTag;
    /// Returns each chunk's size in bytes.
    fn chunk_size(&self) -> u32;
    /// Returns how many chunks it has.
    fn chunks(&self) -> u32;
    /// Returns a raw pointer to the memory's first byte, for a program that moves chunks through
    /// the raw bursts: a chunk's bytes may be read or written through it only while the program
    /// holds that chunk.
    fn as_ptr(&self) -> *mut u8;
    /// Returns the memory's length in bytes.
    fn len(&self) -> usize;
    /// Returns whether the memory is empty (never, for a UMEM a part made).
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Returns the bytes of `frame`'s chunk.
    ///
    /// # Panics
    ///
    /// When `frame` is a chunk of another UMEM.
    #[track_caller]
    fn bytes<'a>(&'a self, frame: &'a crate::Frame) -> &'a [u8];
    /// Returns the bytes of `frame`'s chunk, to write.
    ///
    /// # Panics
    ///
    /// When `frame` is a chunk of another UMEM.
    #[track_caller]
    fn bytes_mut<'a>(&'a self, frame: &'a mut crate::Frame) -> &'a mut [u8];
    /// Takes up to `max` chunks that were never handed out, as a run of chunk indices: each
    /// index is answered once in the UMEM's life. [`issue`](Self::issue) is built on it, and a
    /// memory layer that books the UMEM's chunks as its own parts takes them here first, so the
    /// UMEM never issues them ([`Frame::from_booked`](crate::Frame::from_booked)).
    fn take_unissued(&self, max: u32) -> Range<u32>;
    /// Returns how many chunks [`take_unissued`](Self::take_unissued) has handed out: every
    /// index below it was taken once, and none at or above it.
    fn taken(&self) -> u32;
    /// Fills `into` with tokens of chunks never handed out, and answers how many: each chunk is
    /// issued once in the UMEM's life, and 0 once all are.
    ///
    /// # Panics
    ///
    /// When `into` was made for another UMEM.
    #[track_caller]
    fn issue<const N: usize>(&self, into: &mut Frames<N>) -> usize {
        if into.tag() != self.tag().get() {
            foreign("a container", into.tag(), self.tag().get());
        }
        let run = self.take_unissued(u32::try_from(into.room()).unwrap_or(u32::MAX));
        let chunk = u64::from(self.chunk_size());
        let spare = into.spare();
        let mut n = 0;
        for (slot, index) in spare.iter_mut().zip(run) {
            *slot = u64::from(index) * chunk;
            n += 1;
        }
        into.took(n);
        n
    }
}

/// The receive half of an `AF_XDP` socket, from [`Net::xdp_bind`](crate::Net::xdp_bind): its rx
/// ring, which the kernel fills with frames, and its fill ring, through which the program gives
/// the kernel chunks to receive into.
///
/// The bursts touch only memory the program shares with the kernel: they call nothing, wait for
/// nothing and are told to no world. Each takes `&mut self`, which is the rings' rule of one
/// producer and one consumer. In a child forked from the process that bound the socket they
/// move nothing.
///
/// # Safety
///
/// The provided [`receive`](Self::receive) mints [`Frame`](crate::Frame)s from what
/// [`receive_descs`](Self::receive_descs) answers, so an implementer promises:
/// [`tag`](Self::tag) and [`chunk_size`](Self::chunk_size) are those of the UMEM the socket is
/// bound on; `receive_descs` answers only addresses of chunks the kernel was given through this
/// socket's fill ring and has handed back, each once for each giving; and an implementation that
/// overrides a provided method mints only as the provided one does.
#[expect(unsafe_code, reason = "a contract: the provided receive mints the right to a chunk from the implementer's answers")]
pub unsafe trait XdpRx: fmt::Debug {
    /// Returns the tag of the UMEM the socket is bound on.
    fn tag(&self) -> XdpTag;
    /// Returns the size of that UMEM's chunks, in bytes.
    fn chunk_size(&self) -> u32;
    /// Returns whether the kernel granted zero-copy mode, read at the bind.
    fn zero_copy(&self) -> bool;
    /// Returns whether the socket was bound with need-wakeup.
    fn need_wakeup(&self) -> bool;
    /// Returns whether the kernel must be kicked ([`Net::xdp_kick_rx`](crate::Net::xdp_kick_rx))
    /// before it takes what was put on the fill ring: with need-wakeup, what the ring's flag
    /// word says, a hint read without a call; without it, never.
    fn needs_kick(&self) -> bool;
    /// Gives the kernel chunks to receive into: writes the first of `addrs` that fit on the fill
    /// ring and answers how many; the rest stay the caller's. 0 when the ring is full.
    ///
    /// # Safety
    ///
    /// Each address is a chunk of the socket's UMEM that the program holds; the program reads
    /// and writes none of the chunks taken, and holds no token of one, until the rx ring
    /// returns it.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn fill_addrs(&mut self, addrs: &[u64]) -> usize;
    /// Takes the frames that arrived: writes their descriptors at the start of `descs`, as many
    /// as it has room for, and answers how many. 0 when none has arrived. Each chunk named is
    /// the program's again.
    fn receive_descs(&mut self, descs: &mut [XdpDesc]) -> usize;
    /// Gives the kernel the oldest chunks of `frames` to receive into, as many as fit on the
    /// fill ring, and answers how many; the rest stay in `frames`.
    ///
    /// # Panics
    ///
    /// When `frames` was made for another UMEM than the socket's.
    #[inline]
    #[track_caller]
    fn fill<const N: usize>(&mut self, frames: &mut Frames<N>) -> usize {
        if frames.tag() != self.tag().get() {
            foreign("a container", frames.tag(), self.tag().get());
        }
        #[expect(unsafe_code, reason = "the tokens the container consumed are the proof the raw burst asks for")]
        // SAFETY: every address in `frames` came from a token of this socket's UMEM (the tag,
        // compared at each push and just now), which the program gave up by pushing it; the
        // addresses the burst takes are forgotten below, so no token of them is left.
        let n = unsafe { self.fill_addrs(frames.held()) };
        frames.gave(n);
        n
    }
    /// Takes the frames that arrived into `into`, as many as it has room for, and answers how
    /// many.
    ///
    /// # Panics
    ///
    /// When `into` was made for another UMEM than the socket's.
    #[inline]
    #[track_caller]
    fn receive<const N: usize>(&mut self, into: &mut Received<N>) -> usize {
        if into.tag() != self.tag().get() {
            foreign("a container", into.tag(), self.tag().get());
        }
        let n = self.receive_descs(into.spare());
        into.took(n);
        n
    }
}

/// The transmit half of an `AF_XDP` socket, from [`Net::xdp_bind`](crate::Net::xdp_bind): its tx
/// ring, on which the program puts frames to send, and its completion ring, through which the
/// kernel returns their chunks.
///
/// As [`XdpRx`]: the bursts touch shared memory only, take `&mut self`, and move nothing in a
/// forked child. A completion says the chunk is the program's again, not that the frame
/// reached anyone.
///
/// # Safety
///
/// The provided [`complete`](Self::complete) mints [`Frame`](crate::Frame)s from what
/// [`complete_addrs`](Self::complete_addrs) answers, so an implementer promises:
/// [`tag`](Self::tag) and [`chunk_size`](Self::chunk_size) are those of the UMEM the socket is
/// bound on; `complete_addrs` answers only addresses of chunks given to the kernel through this
/// socket's tx ring and handed back, each once for each giving; and an implementation that
/// overrides a provided method mints only as the provided one does.
#[expect(unsafe_code, reason = "a contract: the provided complete mints the right to a chunk from the implementer's answers")]
pub unsafe trait XdpTx: fmt::Debug {
    /// Returns the tag of the UMEM the socket is bound on.
    fn tag(&self) -> XdpTag;
    /// Returns the size of that UMEM's chunks, in bytes.
    fn chunk_size(&self) -> u32;
    /// Returns whether the kernel granted zero-copy mode, read at the bind.
    fn zero_copy(&self) -> bool;
    /// Returns whether the socket was bound with need-wakeup.
    fn need_wakeup(&self) -> bool;
    /// Returns whether the kernel must be kicked ([`Net::xdp_kick_tx`](crate::Net::xdp_kick_tx))
    /// before it sends what was put on the tx ring: with need-wakeup, what the ring's flag word
    /// says, a hint read without a call; without it, always, in copy mode and in zero-copy (a
    /// zero-copy driver that is not kicked sends at its next interrupt, whenever that is).
    fn needs_kick(&self) -> bool;
    /// Gives the kernel frames to send: writes the first of `descs` that fit on the tx ring and
    /// answers how many; the rest stay the caller's. 0 when the ring is full.
    ///
    /// # Safety
    ///
    /// Each descriptor names bytes inside one chunk of the socket's UMEM that the program
    /// holds; the program writes none of the chunks taken, and holds no token of one, until the
    /// completion ring returns it.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn transmit_descs(&mut self, descs: &[XdpDesc]) -> usize;
    /// Takes back the chunks the kernel has finished with: writes the addresses their frames
    /// were sent from at the start of `addrs`, as many as it has room for, and answers how many.
    fn complete_addrs(&mut self, addrs: &mut [u64]) -> usize;
    /// Gives the kernel the oldest frames of `out` to send, as many as fit on the tx ring, and
    /// answers how many; the rest stay in `out`, in order.
    ///
    /// # Panics
    ///
    /// When `out` was made for another UMEM than the socket's.
    #[inline]
    #[track_caller]
    fn transmit<const N: usize>(&mut self, out: &mut Outgoing<N>) -> usize {
        if out.tag() != self.tag().get() {
            foreign("a container", out.tag(), self.tag().get());
        }
        #[expect(unsafe_code, reason = "the tokens the container consumed are the proof the raw burst asks for")]
        // SAFETY: every descriptor in `out` was written from a token of this socket's UMEM (the
        // tag, compared at each push and just now) and a range checked to lie in its chunk, and
        // the program gave the token up by pushing it; the descriptors the burst takes are
        // forgotten below, so no token of their chunks is left.
        let n = unsafe { self.transmit_descs(out.waiting()) };
        out.gave(n);
        n
    }
    /// Takes back into `frames` the chunks the kernel has finished with, as many as it has room
    /// for, and answers how many.
    ///
    /// # Panics
    ///
    /// When `frames` was made for another UMEM than the socket's.
    #[inline]
    #[track_caller]
    fn complete<const N: usize>(&mut self, frames: &mut Frames<N>) -> usize {
        if frames.tag() != self.tag().get() {
            foreign("a container", frames.tag(), self.tag().get());
        }
        let n = self.complete_addrs(frames.spare());
        frames.took(n);
        n
    }
}

#[expect(unsafe_code, reason = "an uninhabited type: no method is ever called")]
// SAFETY: `Never` has no value, so no method runs and nothing is minted.
unsafe impl XdpUmem for Never {
    fn tag(&self) -> XdpTag {
        self.absurd()
    }
    fn chunk_size(&self) -> u32 {
        self.absurd()
    }
    fn chunks(&self) -> u32 {
        self.absurd()
    }
    fn as_ptr(&self) -> *mut u8 {
        self.absurd()
    }
    fn len(&self) -> usize {
        self.absurd()
    }
    fn bytes<'a>(&'a self, _: &'a crate::Frame) -> &'a [u8] {
        self.absurd()
    }
    fn bytes_mut<'a>(&'a self, _: &'a mut crate::Frame) -> &'a mut [u8] {
        self.absurd()
    }
    fn take_unissued(&self, _: u32) -> Range<u32> {
        self.absurd()
    }
    fn taken(&self) -> u32 {
        self.absurd()
    }
}

#[expect(unsafe_code, reason = "an uninhabited type: no method is ever called")]
// SAFETY: `Never` has no value, so no method runs and nothing is minted.
unsafe impl XdpRx for Never {
    fn tag(&self) -> XdpTag {
        self.absurd()
    }
    fn chunk_size(&self) -> u32 {
        self.absurd()
    }
    fn zero_copy(&self) -> bool {
        self.absurd()
    }
    fn need_wakeup(&self) -> bool {
        self.absurd()
    }
    fn needs_kick(&self) -> bool {
        self.absurd()
    }
    #[expect(unsafe_code, reason = "a contract no value of the type exists to reach")]
    unsafe fn fill_addrs(&mut self, _: &[u64]) -> usize {
        self.absurd()
    }
    fn receive_descs(&mut self, _: &mut [XdpDesc]) -> usize {
        self.absurd()
    }
}

#[expect(unsafe_code, reason = "an uninhabited type: no method is ever called")]
// SAFETY: `Never` has no value, so no method runs and nothing is minted.
unsafe impl XdpTx for Never {
    fn tag(&self) -> XdpTag {
        self.absurd()
    }
    fn chunk_size(&self) -> u32 {
        self.absurd()
    }
    fn zero_copy(&self) -> bool {
        self.absurd()
    }
    fn need_wakeup(&self) -> bool {
        self.absurd()
    }
    fn needs_kick(&self) -> bool {
        self.absurd()
    }
    #[expect(unsafe_code, reason = "a contract no value of the type exists to reach")]
    unsafe fn transmit_descs(&mut self, _: &[XdpDesc]) -> usize {
        self.absurd()
    }
    fn complete_addrs(&mut self, _: &mut [u64]) -> usize {
        self.absurd()
    }
}
