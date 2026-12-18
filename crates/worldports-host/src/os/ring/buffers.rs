//! The books of the caller's registered ranges: each entry of the buffer table's caller range,
//! its generation and its count of fixed operations out, and each operation's slice, so the
//! completion hands it back. Pure logic, no memory and no system call.
//!
//! The caller's entries are the top of the ring's buffer table, `MAX_SLOTS - entries` up, so the
//! slots, which grow from 0 as receive pools are added, never reach them.
//!
//! The rules are `ring_fixed`'s: a push counts its slice in, the final completion counts it
//! out, and an entry is emptied only at a count of zero. An emptied entry is unpinning until the
//! kernel posts its registration's tag, which it does once it has dropped the pages; only then is
//! the index handed out again.

use std::{vec, vec::Vec};

use super::layout::MAX_SLOTS;

/// Where a caller entry is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Place {
    /// Nothing registered, nothing pinned: the index may be handed out.
    #[default]
    Empty,
    /// A range registered at the entry's generation.
    Registered,
    /// Emptied, its last registration's pages still pinned until its tag is reaped.
    Unpinning,
}

/// The bit of a completion's low word that marks a registration's tag.
const TAG: u32 = 1 << 31;

/// One caller entry's books.
#[derive(Clone, Copy, Debug, Default)]
struct BufferBook {
    generation: u32,
    place: Place,
    addr: usize,
    len: usize,
    /// Fixed operations naming it pushed and not finally completed.
    count: u32,
    /// Its last registration's pages were dropped, and no drain has reported it yet.
    untold: bool,
}

/// What a fixed operation in flight names: the entry's table index, its generation, the offset
/// and length inside it, and the file-offset alignment its slice was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FixedOut {
    pub(crate) index: u32,
    pub(crate) generation: u32,
    pub(crate) offset: usize,
    pub(crate) len: u32,
    pub(crate) offset_align: u32,
}

/// Why the books refused a claim or a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BufferRefusal {
    /// No entry at the claim's index and generation: given back, or another ring's.
    Stale,
    /// A fixed operation naming the entry is out.
    Busy,
}

/// The caller entries' books, and each operation index's slice.
#[derive(Debug)]
pub(crate) struct Buffers {
    /// The table index of the first caller entry.
    base: u32,
    books: Vec<BufferBook>,
    out: Vec<Option<FixedOut>>,
    in_flight: u32,
}

impl Buffers {
    /// Books for `entries` caller entries and `ops` operation indices.
    pub(crate) fn new(entries: u32, ops: u32) -> Self {
        Self {
            base: MAX_SLOTS - entries.min(MAX_SLOTS),
            books: vec![BufferBook::default(); entries as usize],
            out: vec![None; ops as usize],
            in_flight: 0,
        }
    }

    /// Returns the first empty entry's table index.
    pub(crate) fn vacant(&self) -> Option<u32> {
        let n = self.books.iter().position(|b| b.place == Place::Empty)?;
        Some(self.base + u32::try_from(n).ok()?)
    }

    /// Returns the generation entry `index` is registered at next.
    pub(crate) fn next_generation(&self, index: u32) -> u32 {
        self.books[(index - self.base) as usize].generation
    }

    /// Books entry `index` registered over `len` bytes at `addr`, and returns its generation.
    pub(crate) fn registered(&mut self, index: u32, addr: usize, len: usize) -> u32 {
        let b = &mut self.books[(index - self.base) as usize];
        *b = BufferBook {
            generation: b.generation,
            place: Place::Registered,
            addr,
            len,
            count: 0,
            untold: b.untold,
        };
        b.generation
    }

    /// Returns the address and length of entry `index` at `generation`.
    pub(crate) fn live(&self, index: u32, generation: u32) -> Result<(usize, usize), BufferRefusal> {
        let b = index.checked_sub(self.base).and_then(|n| self.books.get(n as usize)).ok_or(BufferRefusal::Stale)?;
        if b.place == Place::Registered && b.generation == generation {
            Ok((b.addr, b.len))
        } else {
            Err(BufferRefusal::Stale)
        }
    }

    /// Counts `fixed` in at operation index `k`, at its push.
    pub(crate) fn pushed(&mut self, k: usize, fixed: FixedOut) {
        self.books[(fixed.index - self.base) as usize].count += 1;
        self.in_flight += 1;
        self.out[k] = Some(fixed);
    }

    /// Counts operation index `k`'s slice out, at its final completion, and returns it.
    pub(crate) fn ended(&mut self, k: usize) -> Option<FixedOut> {
        let fixed = self.out.get_mut(k)?.take()?;
        self.books[(fixed.index - self.base) as usize].count -= 1;
        self.in_flight -= 1;
        Some(fixed)
    }

    /// Checks entry `index` at `generation` may be emptied: live, with nothing out.
    pub(crate) fn may_empty(&self, index: u32, generation: u32) -> Result<(), BufferRefusal> {
        self.live(index, generation)?;
        if self.books[(index - self.base) as usize].count == 0 { Ok(()) } else { Err(BufferRefusal::Busy) }
    }

    /// Books entry `index` emptied: a later claim of it is stale, and it is unpinning until its
    /// tag is reaped.
    pub(crate) fn emptied(&mut self, index: u32) {
        let b = &mut self.books[(index - self.base) as usize];
        b.place = Place::Unpinning;
        b.generation = b.generation.wrapping_add(1);
        // A release not yet drained is superseded: the drain reports the latest one.
        b.untold = false;
    }

    /// Returns the tag of entry `index`'s registration at `generation`: the `user_data` of the
    /// completion the kernel posts once it has dropped that registration's pages. Its low word's
    /// top bit is set, past any operation index, so no operation's completion is read as one.
    pub(crate) const fn tag(index: u32, generation: u32) -> u64 {
        ((generation as u64) << 32) | (TAG | index) as u64
    }

    /// Reads a completion's `user_data` as a registration's tag: books its entry unpinned when it
    /// names this ring's entry at the generation just emptied, and answers whether it was a tag.
    pub(crate) fn unpinned(&mut self, user_data: u64) -> bool {
        #[expect(clippy::cast_possible_truncation, reason = "the low word is the index and the tag bit")]
        let low = user_data as u32;
        if low & TAG == 0 {
            return false;
        }
        let generation = (user_data >> 32) as u32;
        if let Some(b) = (low & !TAG).checked_sub(self.base).and_then(|n| self.books.get_mut(n as usize))
            && b.place == Place::Unpinning
            && b.generation == generation.wrapping_add(1)
        {
            b.place = Place::Empty;
            b.untold = true;
        }
        true
    }

    /// Returns whether entry `index`'s registration at `generation` has had its pages dropped:
    /// anything but the entry unpinning from that very registration.
    pub(crate) fn released(&self, index: u32, generation: u32) -> bool {
        index
            .checked_sub(self.base)
            .and_then(|n| self.books.get(n as usize))
            .is_none_or(|b| !(b.place == Place::Unpinning && b.generation == generation.wrapping_add(1)))
    }

    /// Calls `each` with the index and registration generation of every entry released since the
    /// last drain, and marks it reported.
    pub(crate) fn drain_released(&mut self, mut each: impl FnMut(u32, u32)) {
        for (n, b) in (0u32..).zip(&mut self.books) {
            if b.untold {
                b.untold = false;
                each(self.base + n, b.generation.wrapping_sub(1));
            }
        }
    }

    /// Returns how many entries are emptied and still pinned.
    pub(crate) fn unpinning(&self) -> u32 {
        u32::try_from(self.books.iter().filter(|b| b.place == Place::Unpinning).count()).unwrap_or(u32::MAX)
    }

    /// Returns how many entries the caller's range has.
    pub(crate) fn entries(&self) -> u32 {
        u32::try_from(self.books.len()).unwrap_or(u32::MAX)
    }

    /// Returns how many entries are registered.
    pub(crate) fn registered_count(&self) -> u32 {
        u32::try_from(self.books.iter().filter(|b| b.place == Place::Registered).count()).unwrap_or(u32::MAX)
    }

    /// Returns how many fixed operations are out.
    pub(crate) const fn in_flight(&self) -> u32 {
        self.in_flight
    }
}

#[cfg(test)]
mod tests {
    use super::{BufferRefusal, Buffers, FixedOut, MAX_SLOTS};

    fn out(index: u32, generation: u32) -> FixedOut {
        FixedOut {
            index,
            generation,
            offset: 0,
            len: 4096,
            offset_align: 1,
        }
    }

    #[test]
    fn an_entry_with_a_slice_out_is_not_emptied() {
        let mut b = Buffers::new(2, 4);
        let i = b.vacant().expect("an empty entry");
        assert_eq!(i, MAX_SLOTS - 2, "the caller's entries are the table's top");
        let g = b.registered(i, 0x1000, 8192);
        b.pushed(3, out(i, g));
        assert_eq!(b.may_empty(i, g), Err(BufferRefusal::Busy));
        assert_eq!(b.ended(3), Some(out(i, g)));
        assert_eq!(b.ended(3), None, "a slice is counted out once");
        assert_eq!(b.may_empty(i, g), Ok(()));
        b.emptied(i);
        assert_eq!(b.live(i, g), Err(BufferRefusal::Stale));
        assert_eq!((b.vacant(), b.unpinning()), (Some(i + 1), 1), "an emptied entry waits for its tag");
        assert!(!b.unpinned(3 | (u64::from(g) << 32)), "an operation's completion is no tag");
        assert!(b.unpinned(Buffers::tag(i, g.wrapping_add(1))), "a tag of a later registration");
        assert_eq!(b.unpinning(), 1, "is read as a tag, and leaves the entry unpinning");
        assert!(b.unpinned(Buffers::tag(i, g)));
        assert_eq!((b.vacant(), b.unpinning()), (Some(i), 0));
        let again = b.registered(i, 0x3000, 4096);
        assert_ne!(again, g, "a stale claim of the entry is refused after it is registered again");
    }

    #[test]
    fn the_counts_follow_the_slices() {
        let mut b = Buffers::new(2, 4);
        let (i, j) = (MAX_SLOTS - 2, MAX_SLOTS - 1);
        let (gi, gj) = (b.registered(i, 0, 4096), b.registered(j, 0, 4096));
        assert_eq!(b.vacant(), None);
        b.pushed(0, out(i, gi));
        b.pushed(1, out(j, gj));
        assert_eq!((b.registered_count(), b.in_flight()), (2, 2));
        let _ = b.ended(1);
        assert_eq!(b.may_empty(j, gj), Ok(()));
        assert_eq!(b.may_empty(i, gi), Err(BufferRefusal::Busy));
        assert_eq!(b.live(MAX_SLOTS - 3, 0), Err(BufferRefusal::Stale), "a ring slot's index is no caller entry");
        assert_eq!(b.live(MAX_SLOTS, 0), Err(BufferRefusal::Stale), "past the table");
    }

    #[test]
    fn a_release_is_read_and_drained_once_on_its_tag() {
        let mut b = Buffers::new(1, 1);
        let i = MAX_SLOTS - 1;
        let g = b.registered(i, 0, 4096);
        b.emptied(i);
        let drained = |b: &mut Buffers| {
            let mut seen = Vec::new();
            b.drain_released(|index, generation| seen.push((index, generation)));
            seen
        };
        assert!(!b.released(i, g), "unpinning until its tag is reaped");
        assert_eq!(drained(&mut b), []);
        assert!(b.unpinned(Buffers::tag(i, g)));
        assert!(b.released(i, g));
        assert_eq!(drained(&mut b), [(i, g)]);
        assert_eq!(drained(&mut b), [], "drained once");
        let h = b.registered(i, 0, 4096);
        b.emptied(i);
        assert!(b.released(i, g) && !b.released(i, h), "the earlier release stays released");
        assert!(b.unpinned(Buffers::tag(i, h)));
        assert_eq!(drained(&mut b), [(i, h)]);
    }
}
