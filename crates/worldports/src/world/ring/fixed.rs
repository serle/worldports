//! A caller's range registered in a ring's buffer table: [`FixedSlice`], the token a fixed read
//! or write names a part of it by, and [`DioAlign`], the direct-I/O alignment a slice is checked
//! against.

use core::{fmt, num::NonZeroU64, ops::Range};
use std::{format, io};

use super::{BufferIndex, RingId};
use crate::{AsDescriptor, Fs, StatxMask};

/// A file's direct-I/O alignment (`STATX_DIOALIGN`): the alignment, in bytes, of the memory a
/// direct read or write moves and of the file offset and length it names.
///
/// ```
/// use worldports::DioAlign;
///
/// let ext4 = DioAlign::new(512, 512);
/// assert!(ext4.fits(4096, 8192));
/// assert!(!ext4.fits(4096 + 8, 8192));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DioAlign {
    /// The alignment of the memory's address (`stx_dio_mem_align`).
    pub memory: u32,
    /// The alignment of the file offset and of the length (`stx_dio_offset_align`).
    pub offset: u32,
}

impl DioAlign {
    /// Returns the alignment of `memory` bytes for addresses and `offset` bytes for offsets and
    /// lengths.
    #[must_use]
    pub const fn new(memory: u32, offset: u32) -> Self {
        Self { memory, offset }
    }

    /// Returns the direct-I/O alignment of the open file `fd` (`statx(2)` with `STATX_DIOALIGN`),
    /// or `None` where its file system offers no direct I/O. Made through [`Fs::statx`], so it
    /// is told as `fs.statx`.
    ///
    /// # Errors
    ///
    /// As [`Fs::statx`].
    pub fn of<F: Fs>(fs: &F, fd: &impl AsDescriptor<F>) -> io::Result<Option<Self>> {
        let st = fs.statx(fd, StatxMask::DIOALIGN)?;
        let offered = st.mask.contains(StatxMask::DIOALIGN) && st.dio_mem_align != 0 && st.dio_offset_align != 0;
        Ok(offered.then(|| Self::new(st.dio_mem_align, st.dio_offset_align)))
    }

    /// Returns whether memory at `addr`, `len` bytes long, is aligned for direct I/O.
    #[must_use]
    pub const fn fits(self, addr: usize, len: usize) -> bool {
        aligned(addr, self.memory) && aligned(len, self.offset)
    }
}

/// Whether `n` is a multiple of `align`; any `n` is when `align` is 0 or 1.
const fn aligned(n: usize, align: u32) -> bool {
    align <= 1 || n.is_multiple_of(align as usize)
}

/// A part of a caller's registered range that a fixed read or write names: the entry, its
/// generation, the offset and length inside it, and the file-offset alignment it was checked for.
/// No pointer.
///
/// Made by [`BufferIndex::slice`] from a claim, never from numbers alone, and held by a memory
/// layer's part as its [`DirectBuffer::slice`](crate::DirectBuffer::slice). A slice holds nothing,
/// so copying or dropping one is harmless: the promise about its bytes is made where a fixed
/// operation is made of it (the `unsafe` [`RingOp::read_fixed`](crate::RingOp::read_fixed) and
/// [`RingOp::write_fixed`](crate::RingOp::write_fixed)). What protects the entry is the ring's
/// count of its operations pushed and not yet reaped, which refuses
/// [`Os::ring_unregister_buffer`](crate::Os::ring_unregister_buffer) until it is zero, and its
/// generation, which the ring refuses once the entry is given back.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedSlice {
    pub(super) ring: NonZeroU64,
    pub(super) index: u32,
    pub(super) generation: u32,
    pub(super) offset: usize,
    pub(super) len: u32,
    pub(super) offset_align: u32,
}

impl FixedSlice {
    /// Returns the name of the ring whose buffer table holds the slice's range.
    #[must_use]
    pub const fn ring(&self) -> RingId {
        RingId(self.ring)
    }

    /// Returns the slice's length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Returns whether the slice is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the alignment a file offset the slice is read or written at must have: 1 when the
    /// slice was made with no alignment.
    #[must_use]
    pub const fn offset_align(&self) -> u32 {
        if self.offset_align == 0 { 1 } else { self.offset_align }
    }
}

impl fmt::Debug for FixedSlice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FixedSlice({}@{} [{}; {}] of ring {})", self.index, self.generation, self.offset, self.len, self.ring)
    }
}

impl BufferIndex {
    /// Returns a slice of `range` inside the registered range, checked against `align` when the
    /// file is read or written directly.
    ///
    /// A slice is only a name for bytes of the entry: the promise about those bytes is made where
    /// a fixed operation is made of it ([`RingOp::read_fixed`](crate::RingOp::read_fixed)).
    ///
    /// ```
    /// use worldports::{DioAlign, RingIdentity};
    ///
    /// let ring = RingIdentity::new();
    /// let buffer = ring.buffer(0, 1, 0x20_0000, 1 << 21);
    /// let slice = buffer.slice(4096..8192, Some(DioAlign::new(512, 512)))?;
    /// assert_eq!(slice.len(), 4096);
    /// assert!(buffer.slice(4096..4100, Some(DioAlign::new(512, 512))).is_err());
    /// # let _ = ring.retire_buffer(buffer);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a range past the registered range's end, longer than 4 GiB, or whose
    /// address or length is off `align`.
    pub fn slice(&self, range: Range<usize>, align: Option<DioAlign>) -> io::Result<FixedSlice> {
        let refuse = |what: &str| io::Error::new(io::ErrorKind::InvalidInput, format!("a fixed slice {what}"));
        if range.start > range.end || range.end > self.len {
            return Err(refuse("past its registered range's end"));
        }
        let len = u32::try_from(range.end - range.start).map_err(|_| refuse("longer than 4 GiB"))?;
        if let Some(align) = align
            && !align.fits(self.addr.wrapping_add(range.start), len as usize)
        {
            return Err(refuse("off the file's direct-I/O alignment"));
        }
        Ok(FixedSlice {
            ring: self.ring,
            index: self.index,
            generation: self.generation,
            offset: range.start,
            len,
            offset_align: align.map_or(1, |a| a.offset.max(1)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::DioAlign;
    use crate::RingIdentity;

    #[test]
    fn a_slice_stays_inside_its_range() {
        let ring = RingIdentity::new();
        let buffer = ring.buffer(1, 1, 0x1000, 8192);
        assert!(buffer.slice(0..8192, None).is_ok());
        assert!(buffer.slice(4096..8193, None).is_err());
        let _ = ring.retire_buffer(buffer);
    }

    #[test]
    fn a_slice_off_the_alignment_is_refused() {
        let ring = RingIdentity::new();
        let buffer = ring.buffer(1, 1, 0x1000 + 8, 8192);
        let align = Some(DioAlign::new(512, 512));
        assert!(buffer.slice(0..512, align).is_err(), "the address is 8 bytes off");
        assert!(buffer.slice(504..1016, align).is_ok());
        assert!(buffer.slice(504..1000, align).is_err(), "the length is off");
        let _ = ring.retire_buffer(buffer);
    }
}
