//! `Frame`, the token of one chunk of a UMEM, and the three fixed containers tokens travel in:
//! [`Frames`], [`Received`] and [`Outgoing`].
//!
//! A container is made for one UMEM and holds raw addresses and that UMEM's tag once. A token's
//! tag is compared when it is pushed; a burst compares the container's tag with its socket's,
//! once, and then moves raw addresses between the container and the ring.

use core::fmt;

use super::xdp::{XdpDesc, XdpTag, XdpUmem};
use crate::XdpBuffer;

/// The bits of a token that hold the chunk's address; the UMEM's tag is above them.
const ADDR_BITS: u32 = 48;
/// The mask of a token's address.
const ADDR_MASK: u64 = (1 << ADDR_BITS) - 1;

/// Stops the program at a token or a container used with another UMEM than its own.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn foreign(what: &str, found: u16, expected: u16) -> ! {
    panic!("{what} of UMEM {found} used with UMEM {expected}: a chunk is given only to its own UMEM's sockets")
}

/// One chunk of one UMEM: the right to read and write its bytes, and to give it to the kernel.
///
/// It is neither `Copy` nor `Clone`. Giving a chunk to the kernel (a fill, a transmit) consumes
/// its token, and the kernel's answer (a receive, a completion) returns it, so the program
/// cannot keep a way to bytes the kernel may write, nor give one chunk twice. The bytes are
/// reached through the UMEM, with the token: [`XdpUmem::bytes`].
///
/// A token that is dropped leaks its chunk until the UMEM is dropped: that is safe, and the
/// containers are `#[must_use]`.
///
/// ```compile_fail,E0382
/// use worldports::{Frame, Frames};
///
/// fn twice<const N: usize>(frames: &mut Frames<N>, frame: Frame) {
///     let _ = frames.push(frame);
///     let _ = frames.push(frame); // error[E0382]: use of moved value
/// }
/// ```
#[must_use = "a dropped token leaks its chunk until the UMEM is dropped"]
#[derive(PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Frame(u64);

impl Frame {
    /// The token of the chunk at `addr` in the UMEM tagged `tag`.
    #[inline]
    pub(super) const fn mint(addr: u64, tag: u16) -> Self {
        Self((addr & ADDR_MASK) | ((tag as u64) << ADDR_BITS))
    }

    /// Returns the token of the chunk at `addr` in the UMEM tagged `tag`, for a program that
    /// moved the chunk through the raw bursts and does its own accounting.
    ///
    /// # Safety
    ///
    /// `addr` is the first byte of a chunk of the UMEM tagged `tag`; the program holds that
    /// chunk (the kernel was not given it, or has returned it); and no other token of it exists.
    #[expect(unsafe_code, reason = "a contract: a token is the right to a chunk's bytes, and enters from a number only here")]
    #[inline]
    pub const unsafe fn from_raw(addr: u64, tag: u16) -> Self {
        Self::mint(addr, tag)
    }

    /// Returns the token of a booked part's chunk, for a poster that posts a memory layer's parts
    /// to a UMEM's rings. The poster finds the part again from the address of the frame the
    /// kernel hands back ([`addr`](Self::addr)).
    ///
    /// The memory layer takes the chunks it books out of the UMEM's own account first, with
    /// [`XdpUmem::take_unissued`], so the UMEM's [`issue`](XdpUmem::issue) never mints a second
    /// token of them.
    ///
    /// # Panics
    ///
    /// If the part's chunk is of another UMEM than `umem`, lies past its end, or was never taken
    /// out of the UMEM's account ([`XdpUmem::taken`]).
    ///
    /// # Safety
    ///
    /// The part's chunk was taken with [`XdpUmem::take_unissued`] by the memory layer that booked
    /// it, and never issued as a frame by [`XdpUmem::issue`]; and no other token of the chunk
    /// exists: the poster mints one per post, and mints again only after the ring has handed the
    /// last one back and it was given up.
    #[expect(unsafe_code, reason = "a contract: a token is the right to a chunk's bytes, one token per chunk")]
    #[inline]
    #[track_caller]
    pub unsafe fn from_booked<B: XdpBuffer + ?Sized>(part: &B, umem: &impl XdpUmem) -> Self {
        let (addr, tag) = (part.xdp_addr(), part.xdp_tag());
        if tag != umem.tag().get() {
            foreign("a booked part", tag, umem.tag().get());
        }
        let end = addr.saturating_add(u64::from(umem.chunk_size()));
        assert!(
            addr % u64::from(umem.chunk_size()) == 0 && usize::try_from(end).is_ok_and(|end| end <= umem.len()),
            "a booked part's chunk at {addr} is not a chunk of its UMEM"
        );
        assert!(
            addr / u64::from(umem.chunk_size()) < u64::from(umem.taken()),
            "a booked part's chunk at {addr} was never taken out of its UMEM's account"
        );
        Self::mint(addr, tag)
    }

    /// Returns the chunk's address: its byte offset from the start of its UMEM.
    #[inline]
    #[must_use]
    pub const fn addr(&self) -> u64 {
        self.0 & ADDR_MASK
    }

    /// Returns the tag of the UMEM the chunk belongs to.
    #[inline]
    #[must_use]
    pub const fn tag(&self) -> u16 {
        (self.0 >> ADDR_BITS) as u16
    }

    /// Gives the token up for its chunk's address: the chunk is then the caller's to account
    /// for, through the raw bursts.
    #[inline]
    #[must_use]
    pub const fn into_addr(self) -> u64 {
        self.0 & ADDR_MASK
    }
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame({:#x} of UMEM {})", self.addr(), self.tag())
    }
}

/// A stack of up to `N` chunks of one UMEM that the program holds: what a fill takes from and a
/// completion returns to. No allocation.
#[must_use = "the tokens in a dropped container leak their chunks until the UMEM is dropped"]
pub struct Frames<const N: usize> {
    addrs: [u64; N],
    len: usize,
    tag: u16,
    chunk_size: u32,
}

impl<const N: usize> Frames<N> {
    /// Returns an empty stack for chunks of `umem`.
    #[inline]
    pub fn new(umem: &impl XdpUmem) -> Self {
        Self::tagged(umem.tag().get(), umem.chunk_size())
    }

    /// Returns an empty container for the UMEM tagged `tag`, with no UMEM at hand: on a thread
    /// that holds only a socket's half, from its `tag()` and `chunk_size()`.
    ///
    /// # Safety
    ///
    /// `tag` and `chunk_size` are those of one UMEM.
    #[expect(unsafe_code, reason = "a contract: the chunk size is what cuts an address into a chunk and an offset")]
    #[inline]
    pub const unsafe fn with_tag(tag: XdpTag, chunk_size: u32) -> Self {
        Self::tagged(tag.get(), chunk_size)
    }

    /// Returns an empty stack for chunks of `chunk_size` bytes of the UMEM tagged `tag`.
    #[inline]
    const fn tagged(tag: u16, chunk_size: u32) -> Self {
        Self {
            addrs: [0; N],
            len: 0,
            tag,
            chunk_size,
        }
    }

    /// Returns how many chunks it holds.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns whether it holds none.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns how many more it can hold.
    #[inline]
    #[must_use]
    pub const fn room(&self) -> usize {
        N - self.len
    }

    /// Returns the tag of the UMEM its chunks belong to.
    #[inline]
    #[must_use]
    pub const fn tag(&self) -> u16 {
        self.tag
    }

    /// Puts `frame` on the stack.
    ///
    /// # Errors
    ///
    /// The token, handed back, when the stack is full.
    ///
    /// # Panics
    ///
    /// When `frame` is a chunk of another UMEM.
    #[inline]
    #[track_caller]
    pub fn push(&mut self, frame: Frame) -> Result<(), Frame> {
        if frame.tag() != self.tag {
            foreign("a frame", frame.tag(), self.tag);
        }
        match self.addrs.get_mut(self.len) {
            Some(slot) => {
                *slot = frame.into_addr();
                self.len += 1;
                Ok(())
            }
            None => Err(frame),
        }
    }

    /// Takes the chunk last put on the stack.
    #[inline]
    pub fn pop(&mut self) -> Option<Frame> {
        self.len = self.len.checked_sub(1)?;
        self.addrs.get(self.len).map(|&addr| Frame::mint(addr, self.tag))
    }

    /// The addresses held, oldest first.
    #[inline]
    pub(super) fn held(&self) -> &[u64] {
        self.addrs.get(..self.len).unwrap_or(&[])
    }

    /// Forgets the `n` oldest addresses, which a burst gave to the kernel.
    #[inline]
    pub(super) fn gave(&mut self, n: usize) {
        let n = n.min(self.len);
        if n < self.len {
            self.addrs.copy_within(n..self.len, 0);
        }
        self.len -= n;
    }

    /// The room past the addresses held, for a burst to write what the kernel returned.
    #[inline]
    pub(super) fn spare(&mut self) -> &mut [u64] {
        self.addrs.get_mut(self.len..).unwrap_or(&mut [])
    }

    /// Counts the first `n` addresses of [`spare`](Self::spare) as held, each cut down to its
    /// chunk's first byte: a completion carries the address a frame was sent from, which may
    /// be inside its chunk.
    #[inline]
    pub(super) fn took(&mut self, n: usize) {
        let base = !u64::from(self.chunk_size.wrapping_sub(1));
        let end = (self.len + n).min(N);
        if let Some(new) = self.addrs.get_mut(self.len..end) {
            for addr in new {
                *addr &= base;
            }
        }
        self.len = end;
    }
}

impl<const N: usize> fmt::Debug for Frames<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frames({} of {N}, UMEM {})", self.len, self.tag)
    }
}

/// One frame that arrived: its chunk's token, and where in the chunk the frame's bytes are.
#[must_use = "a dropped frame leaks its chunk until the UMEM is dropped"]
#[derive(Debug)]
pub struct ReceivedFrame {
    frame: Frame,
    offset: u32,
    len: u32,
}

impl ReceivedFrame {
    /// Returns the offset of the frame's first byte in its chunk: the headroom the kernel left.
    #[inline]
    #[must_use]
    pub const fn offset(&self) -> u32 {
        self.offset
    }

    /// Returns the frame's length in bytes.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.len
    }

    /// Returns whether the frame has no bytes (the kernel delivers none such).
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the frame's bytes, read in place in `umem`.
    ///
    /// # Panics
    ///
    /// When `umem` is not the frame's own, or the kernel's descriptor passes the chunk's end.
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn bytes<'a, U: XdpUmem>(&'a self, umem: &'a U) -> &'a [u8] {
        let (from, to) = (self.offset as usize, self.offset as usize + self.len as usize);
        &umem.bytes(&self.frame)[from..to]
    }

    /// Returns the frame's bytes, to change in place in `umem`.
    ///
    /// # Panics
    ///
    /// As [`bytes`](Self::bytes).
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn bytes_mut<'a, U: XdpUmem>(&'a mut self, umem: &'a U) -> &'a mut [u8] {
        let (from, to) = (self.offset as usize, self.offset as usize + self.len as usize);
        &mut umem.bytes_mut(&mut self.frame)[from..to]
    }

    /// Gives up the frame for its chunk's token: to fill again, or to send.
    #[inline]
    pub fn into_frame(self) -> Frame {
        self.frame
    }
}

/// Up to `N` frames that arrived on one socket, oldest first: what a receive writes. No
/// allocation.
#[must_use = "the frames in a dropped container leak their chunks until the UMEM is dropped"]
pub struct Received<const N: usize> {
    descs: [XdpDesc; N],
    head: usize,
    len: usize,
    tag: u16,
    chunk_size: u32,
}

impl<const N: usize> Received<N> {
    /// Returns an empty container for frames in chunks of `umem`.
    #[inline]
    pub fn new(umem: &impl XdpUmem) -> Self {
        Self::tagged(umem.tag().get(), umem.chunk_size())
    }

    /// Returns an empty container for the UMEM tagged `tag`, with no UMEM at hand: on a thread
    /// that holds only a socket's half, from its `tag()` and `chunk_size()`.
    ///
    /// # Safety
    ///
    /// `tag` and `chunk_size` are those of one UMEM.
    #[expect(unsafe_code, reason = "a contract: the chunk size is what cuts an address into a chunk and an offset")]
    #[inline]
    pub const unsafe fn with_tag(tag: XdpTag, chunk_size: u32) -> Self {
        Self::tagged(tag.get(), chunk_size)
    }

    /// Returns an empty container for frames in chunks of `chunk_size` bytes of the UMEM tagged
    /// `tag`.
    #[inline]
    const fn tagged(tag: u16, chunk_size: u32) -> Self {
        Self {
            descs: [XdpDesc { addr: 0, len: 0, options: 0 }; N],
            head: 0,
            len: 0,
            tag,
            chunk_size,
        }
    }

    /// Returns how many frames wait in it.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len - self.head
    }

    /// Returns whether none waits.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == self.head
    }

    /// Returns the tag of the UMEM its frames' chunks belong to.
    #[inline]
    #[must_use]
    pub const fn tag(&self) -> u16 {
        self.tag
    }

    /// Takes the oldest frame.
    #[inline]
    pub fn pop(&mut self) -> Option<ReceivedFrame> {
        if self.head == self.len {
            return None;
        }
        let desc = *self.descs.get(self.head)?;
        self.head += 1;
        let mask = u64::from(self.chunk_size.wrapping_sub(1));
        #[expect(clippy::cast_possible_truncation, reason = "masked to the chunk's size, a `u32`")]
        let offset = (desc.addr & mask) as u32;
        Some(ReceivedFrame {
            frame: Frame::mint(desc.addr & !mask, self.tag),
            offset,
            len: desc.len,
        })
    }

    /// Takes the frames, oldest first; those not taken stay.
    #[inline]
    pub fn drain(&mut self) -> impl Iterator<Item = ReceivedFrame> + '_ {
        core::iter::from_fn(|| self.pop())
    }

    /// The room for a burst to write the kernel's descriptors.
    #[inline]
    pub(super) fn spare(&mut self) -> &mut [XdpDesc] {
        if self.head == self.len {
            self.head = 0;
            self.len = 0;
        }
        self.descs.get_mut(self.len..).unwrap_or(&mut [])
    }

    /// Counts the first `n` descriptors of [`spare`](Self::spare) as frames that wait.
    #[inline]
    pub(super) fn took(&mut self, n: usize) {
        self.len = (self.len + n).min(N);
    }
}

impl<const N: usize> fmt::Debug for Received<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Received({} of {N}, UMEM {})", self.len(), self.tag)
    }
}

/// Up to `N` frames to send on one socket, in order: what a transmit takes from. No allocation.
#[must_use = "the frames in a dropped container leak their chunks until the UMEM is dropped"]
pub struct Outgoing<const N: usize> {
    descs: [XdpDesc; N],
    head: usize,
    len: usize,
    tag: u16,
    chunk_size: u32,
}

impl<const N: usize> Outgoing<N> {
    /// Returns an empty container for frames in chunks of `umem`.
    #[inline]
    pub fn new(umem: &impl XdpUmem) -> Self {
        Self::tagged(umem.tag().get(), umem.chunk_size())
    }

    /// Returns an empty container for the UMEM tagged `tag`, with no UMEM at hand: on a thread
    /// that holds only a socket's half, from its `tag()` and `chunk_size()`.
    ///
    /// # Safety
    ///
    /// `tag` and `chunk_size` are those of one UMEM.
    #[expect(unsafe_code, reason = "a contract: the chunk size is what cuts an address into a chunk and an offset")]
    #[inline]
    pub const unsafe fn with_tag(tag: XdpTag, chunk_size: u32) -> Self {
        Self::tagged(tag.get(), chunk_size)
    }

    /// Returns an empty container for frames in chunks of `chunk_size` bytes of the UMEM tagged
    /// `tag`.
    #[inline]
    const fn tagged(tag: u16, chunk_size: u32) -> Self {
        Self {
            descs: [XdpDesc { addr: 0, len: 0, options: 0 }; N],
            head: 0,
            len: 0,
            tag,
            chunk_size,
        }
    }

    /// Returns how many frames wait to be sent.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len - self.head
    }

    /// Returns whether none waits.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == self.head
    }

    /// Returns the tag of the UMEM its frames' chunks belong to.
    #[inline]
    #[must_use]
    pub const fn tag(&self) -> u16 {
        self.tag
    }

    /// Returns how many more frames fit.
    #[inline]
    #[must_use]
    pub const fn room(&self) -> usize {
        N - (self.len - self.head)
    }

    /// Adds a frame to send: the `len` bytes at `offset` in `frame`'s chunk.
    ///
    /// # Errors
    ///
    /// The token, handed back, when the container is full.
    ///
    /// # Panics
    ///
    /// When `frame` is a chunk of another UMEM, when `len` is 0, or when `offset + len` passes
    /// the chunk's end: the kernel refuses such a descriptor, and in zero-copy mode a driver
    /// may then never return the chunk.
    #[inline]
    #[track_caller]
    pub fn push(&mut self, frame: Frame, offset: u32, len: u32) -> Result<(), Frame> {
        if frame.tag() != self.tag {
            foreign("a frame", frame.tag(), self.tag);
        }
        assert!(
            len != 0 && u64::from(offset) + u64::from(len) <= u64::from(self.chunk_size),
            "a frame of {len} bytes at {offset} does not fit its chunk of {} bytes",
            self.chunk_size
        );
        if self.len == N {
            if self.head == 0 {
                return Err(frame);
            }
            self.descs.copy_within(self.head..self.len, 0);
            self.len -= self.head;
            self.head = 0;
        }
        match self.descs.get_mut(self.len) {
            Some(slot) => {
                *slot = XdpDesc {
                    addr: frame.into_addr() + u64::from(offset),
                    len,
                    options: 0,
                };
                self.len += 1;
                Ok(())
            }
            None => Err(frame),
        }
    }

    /// Adds a frame that arrived, to send as it is: its chunk, its offset and its length.
    ///
    /// # Errors
    ///
    /// The frame, handed back, when the container is full.
    ///
    /// # Panics
    ///
    /// As [`push`](Self::push).
    #[inline]
    #[track_caller]
    pub fn push_received(&mut self, frame: ReceivedFrame) -> Result<(), ReceivedFrame> {
        let ReceivedFrame { frame, offset, len } = frame;
        self.push(frame, offset, len).map_err(|frame| ReceivedFrame { frame, offset, len })
    }

    /// Takes back the frame added last, unsent, as its chunk's token.
    #[inline]
    pub fn pop(&mut self) -> Option<Frame> {
        if self.head == self.len {
            return None;
        }
        self.len -= 1;
        let mask = u64::from(self.chunk_size.wrapping_sub(1));
        self.descs.get(self.len).map(|desc| Frame::mint(desc.addr & !mask, self.tag))
    }

    /// The descriptors that wait, in order.
    #[inline]
    pub(super) fn waiting(&self) -> &[XdpDesc] {
        self.descs.get(self.head..self.len).unwrap_or(&[])
    }

    /// Forgets the first `n` descriptors, which a burst gave to the kernel.
    #[inline]
    pub(super) fn gave(&mut self, n: usize) {
        self.head = (self.head + n).min(self.len);
        if self.head == self.len {
            self.head = 0;
            self.len = 0;
        }
    }
}

impl<const N: usize> fmt::Debug for Outgoing<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Outgoing({} of {N}, UMEM {})", self.len(), self.tag)
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, Frames, Outgoing, Received};
    use crate::world::net::xdp::XdpDesc;

    const TAG: u16 = 7;

    #[test]
    fn a_token_holds_its_address_and_its_tag() {
        let f = Frame::mint(0x3000, TAG);
        assert_eq!((f.addr(), f.tag()), (0x3000, TAG));
        assert_eq!(format!("{f:?}"), "Frame(0x3000 of UMEM 7)");
        assert_eq!(f.into_addr(), 0x3000);
        assert_eq!(size_of::<Frame>(), 8);
    }

    #[test]
    fn a_stack_hands_back_what_does_not_fit_and_pops_the_last() {
        let mut frames = Frames::<2>::tagged(TAG, 4096);
        assert!(frames.push(Frame::mint(0, TAG)).is_ok());
        assert!(frames.push(Frame::mint(4096, TAG)).is_ok());
        let back = frames.push(Frame::mint(8192, TAG)).expect_err("full");
        assert_eq!(back.addr(), 8192);
        assert_eq!((frames.len(), frames.room()), (2, 0));
        assert_eq!(frames.pop().map(Frame::into_addr), Some(4096));
        assert_eq!(frames.pop().map(Frame::into_addr), Some(0));
        assert!(frames.pop().is_none() && frames.is_empty());
    }

    #[test]
    #[should_panic(expected = "a frame of UMEM 8 used with UMEM 7")]
    fn a_stack_refuses_another_umems_token() {
        let mut frames = Frames::<2>::tagged(TAG, 4096);
        let _ = frames.push(Frame::mint(0, 8));
    }

    #[test]
    fn a_partial_burst_leaves_the_rest_in_order_and_a_completion_is_cut_to_its_chunk() {
        let mut frames = Frames::<4>::tagged(TAG, 2048);
        for addr in [0, 2048, 4096] {
            frames.push(Frame::mint(addr, TAG)).expect("room");
        }
        assert_eq!(frames.held(), [0, 2048, 4096]);
        frames.gave(2);
        assert_eq!(frames.held(), [4096]);
        frames.spare()[..2].copy_from_slice(&[2048 + 300, 6144 + 2047]);
        frames.took(2);
        assert_eq!(frames.held(), [4096, 2048, 6144]);
        frames.gave(9);
        assert!(frames.is_empty());
    }

    #[test]
    fn received_frames_come_out_oldest_first_with_their_offsets() {
        let mut got = Received::<4>::tagged(TAG, 4096);
        assert_eq!(got.spare().len(), 4);
        got.spare()[0] = XdpDesc {
            addr: 4096 + 256,
            len: 60,
            options: 0,
        };
        got.spare()[1] = XdpDesc { addr: 256, len: 1500, options: 0 };
        got.took(2);
        assert_eq!(got.len(), 2);
        let first = got.pop().expect("the first");
        assert_eq!((first.offset(), first.len(), first.is_empty()), (256, 60, false));
        assert_eq!(first.into_frame().addr(), 4096);
        assert_eq!(got.spare().len(), 2, "one still waits: only the room past it");
        let rest: Vec<_> = got.drain().map(|f| (f.offset(), f.len(), f.into_frame().into_addr())).collect();
        assert_eq!(rest, [(256, 1500, 0)]);
        assert!(got.is_empty());
        assert_eq!(got.spare().len(), 4, "emptied: the whole room again");
    }

    #[test]
    fn outgoing_frames_go_in_order_and_room_is_made_from_what_was_sent() {
        let mut out = Outgoing::<2>::tagged(TAG, 4096);
        out.push(Frame::mint(0, TAG), 0, 60).expect("room");
        out.push(Frame::mint(4096, TAG), 256, 1500).expect("room");
        assert_eq!(out.waiting(), [XdpDesc { addr: 0, len: 60, options: 0 }, XdpDesc { addr: 4352, len: 1500, options: 0 }]);
        let back = out.push(Frame::mint(8192, TAG), 0, 1).expect_err("full");
        out.gave(1);
        out.push(back, 0, 64).expect("room where the sent frame was");
        assert_eq!(out.waiting(), [XdpDesc { addr: 4352, len: 1500, options: 0 }, XdpDesc { addr: 8192, len: 64, options: 0 }]);
        assert_eq!(out.pop().map(Frame::into_addr), Some(8192));
        assert_eq!(out.pop().map(Frame::into_addr), Some(4096), "taken back as its chunk, not the frame's offset");
        assert!(out.pop().is_none() && out.is_empty());
    }

    #[test]
    #[should_panic(expected = "does not fit its chunk")]
    fn a_frame_past_its_chunks_end_is_refused() {
        let mut out = Outgoing::<2>::tagged(TAG, 2048);
        let _ = out.push(Frame::mint(0, TAG), 2000, 49);
    }

    #[test]
    #[should_panic(expected = "does not fit its chunk")]
    fn a_frame_of_no_bytes_is_refused() {
        let mut out = Outgoing::<2>::tagged(TAG, 2048);
        let _ = out.push(Frame::mint(0, TAG), 0, 0);
    }
}
