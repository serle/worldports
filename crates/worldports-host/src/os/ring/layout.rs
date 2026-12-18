//! A ring's shape, checked: the configuration the ring accepts, and the layout the kernel
//! answered, each word inside its mapping.

use std::io;

use crate::RingParams;
use worldports::RingConfig;

/// The most slots a ring holds: the kernel's limit on registered buffers, which also keeps a
/// slot's index within a buffer id's 16 bits.
pub(crate) const MAX_SLOTS: u32 = 1 << 14;
/// The most submission entries the kernel makes.
const MAX_ENTRIES: u32 = 1 << 15;
/// The longest registered buffer the kernel takes: 1 GiB.
const MAX_SLOT_LEN: u64 = 1 << 30;
/// The most fixed-file entries the kernel's table holds.
const MAX_FILES: u32 = 1 << 20;

/// `IORING_FEAT_SINGLE_MMAP`, `IORING_FEAT_NODROP` and `IORING_FEAT_EXT_ARG`: one mapping of both
/// rings, no completion ever dropped, and a wait with a timeout.
const NEEDED_FEATURES: u32 = 1 | (1 << 1) | (1 << 8);

/// An `InvalidInput` naming why.
#[cold]
fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

/// The shape the ring makes from a configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    /// Submission entries asked of the kernel.
    pub(crate) entries: u32,
    /// Each slot's length, a whole number of pages.
    pub(crate) slot_len: u32,
    /// The receive pool's slots and its buffer ring's entries, a power of two.
    pub(crate) recv: (u32, u32),
    /// The send pool's slots.
    pub(crate) send: u32,
    /// The fixed files of the ring's range (the kernel's range is as large).
    pub(crate) files: u32,
    /// The buffer table's entries for the caller's ranges, at its top.
    pub(crate) buffers: u32,
}

impl Shape {
    /// Checks `cfg` against what the kernel can hold, the slot length rounded up to `page`.
    pub(crate) fn of(cfg: &RingConfig, page: usize) -> io::Result<Self> {
        if cfg.entries == 0 || cfg.entries > MAX_ENTRIES {
            return Err(invalid("a ring has 1 to 32,768 submission entries"));
        }
        if u64::from(cfg.recv_slots) + u64::from(cfg.send_slots) > u64::from(MAX_SLOTS) {
            return Err(invalid("a ring has at most 16,384 slots"));
        }
        let page = u64::try_from(page).unwrap_or(u64::MAX);
        let slot_len = u64::from(cfg.slot_len.max(1)).next_multiple_of(page);
        if slot_len > MAX_SLOT_LEN {
            return Err(invalid("a slot is at most 1 GiB"));
        }
        if cfg.files == 0 || cfg.files > MAX_FILES / 2 {
            return Err(invalid("a ring has 1 to 524,288 fixed files"));
        }
        if u64::from(cfg.recv_slots) + u64::from(cfg.send_slots) + u64::from(cfg.buffers) > u64::from(MAX_SLOTS) {
            return Err(invalid("a ring's slots and entries for the caller's ranges are at most 16,384 together"));
        }
        Ok(Self {
            entries: cfg.entries,
            slot_len: u32::try_from(slot_len).unwrap_or_else(|_| unreachable!("at most 1 GiB")),
            recv: (cfg.recv_slots, cfg.recv_slots.max(1).next_power_of_two()),
            send: cfg.send_slots,
            files: cfg.files,
            buffers: cfg.buffers,
        })
    }
}

/// Where each word of a ring lies, in the one mapping of both queues, as the kernel answered and
/// the ring checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The mapping of both queues.
    pub(crate) rings_len: usize,
    /// The mapping of the submission entries.
    pub(crate) sqes_len: usize,
    pub(crate) sq_entries: u32,
    pub(crate) cq_entries: u32,
    pub(crate) sq_head: usize,
    pub(crate) sq_tail: usize,
    pub(crate) sq_mask: usize,
    pub(crate) sq_flags: usize,
    pub(crate) cq_head: usize,
    pub(crate) cq_tail: usize,
    pub(crate) cq_mask: usize,
    pub(crate) cqes: usize,
    /// A submission entry's size: 64, or 128 with big entries.
    pub(crate) sqe_size: usize,
    /// A completion entry's size: 16, or 32 with big entries.
    pub(crate) cqe_size: usize,
}

/// An `InvalidData` for a layout the kernel answered that the ring cannot use.
#[cold]
fn bad_layout(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

impl Layout {
    /// Checks the layout `p` answered for a ring of 128-byte submissions (`big`) and 32-byte
    /// completions (`big_cqes`): every word inside the mapping, aligned, and the queues powers of
    /// two.
    pub(crate) fn of(p: &RingParams, big: bool, big_cqes: bool) -> io::Result<Self> {
        if p.features & NEEDED_FEATURES != NEEDED_FEATURES {
            return Err(bad_layout("the kernel's ring lacks one mapping, no-drop completions or timed waits"));
        }
        let (sq_entries, cq_entries) = (p.sq_entries, p.cq_entries);
        if !sq_entries.is_power_of_two() || !cq_entries.is_power_of_two() {
            return Err(bad_layout("a queue's entries are not a power of two"));
        }
        let sqe_size = if big { 128 } else { 64 };
        let cqe_size = if big_cqes { 32 } else { 16 };
        let cqes = p.cq_off.cqes as usize;
        let rings_len = cqes
            .checked_add(cq_entries as usize * cqe_size)
            .ok_or_else(|| bad_layout("the completion entries pass the address space"))?;
        let words = [p.sq_off.head, p.sq_off.tail, p.sq_off.ring_mask, p.sq_off.flags, p.cq_off.head, p.cq_off.tail, p.cq_off.ring_mask];
        if words.iter().any(|&w| !w.is_multiple_of(4) || w as usize + 4 > rings_len) || !cqes.is_multiple_of(16) {
            return Err(bad_layout("a ring word lies outside its mapping, or is misaligned"));
        }
        Ok(Self {
            rings_len,
            sqes_len: sq_entries as usize * sqe_size,
            sq_entries,
            cq_entries,
            sq_head: p.sq_off.head as usize,
            sq_tail: p.sq_off.tail as usize,
            sq_mask: p.sq_off.ring_mask as usize,
            sq_flags: p.sq_off.flags as usize,
            cq_head: p.cq_off.head as usize,
            cq_tail: p.cq_off.tail as usize,
            cq_mask: p.cq_off.ring_mask as usize,
            cqes,
            sqe_size,
            cqe_size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Shape};
    use crate::{CqRingOffsets, RingParams, SqRingOffsets};
    use worldports::RingConfig;

    fn params() -> RingParams {
        RingParams {
            sq_entries: 8,
            cq_entries: 16,
            features: 0x3_ffff,
            sq_off: SqRingOffsets {
                head: 0,
                tail: 64,
                ring_mask: 256,
                ring_entries: 264,
                flags: 276,
                ..SqRingOffsets::default()
            },
            cq_off: CqRingOffsets {
                head: 128,
                tail: 192,
                ring_mask: 260,
                ring_entries: 268,
                overflow: 284,
                cqes: 320,
                ..CqRingOffsets::default()
            },
            ..RingParams::default()
        }
    }

    #[test]
    fn a_layout_inside_its_mapping_is_taken() {
        let l = Layout::of(&params(), false, false).unwrap();
        assert_eq!((l.rings_len, l.sqes_len, l.cqes), (320 + 16 * 16, 8 * 64, 320));
        assert_eq!(Layout::of(&params(), true, true).unwrap().rings_len, 320 + 16 * 32);
    }

    #[test]
    fn a_layout_with_a_word_outside_or_odd_entries_is_refused() {
        let mut p = params();
        p.cq_off.tail = 4096;
        assert_eq!(Layout::of(&p, false, false).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        let mut p = params();
        p.sq_entries = 6;
        assert!(Layout::of(&p, false, false).is_err());
        let mut p = params();
        p.features = 0;
        assert!(Layout::of(&p, false, false).is_err());
    }

    #[test]
    fn a_shape_rounds_its_slots_to_pages_and_refuses_what_the_kernel_cannot_hold() {
        let s = Shape::of(
            &RingConfig {
                slot_len: 100,
                recv_slots: 3,
                ..RingConfig::default()
            },
            4096,
        )
        .unwrap();
        assert_eq!((s.slot_len, s.recv), (4096, (3, 4)));
        assert!(Shape::of(&RingConfig { entries: 0, ..RingConfig::default() }, 4096).is_err());
        assert!(
            Shape::of(
                &RingConfig {
                    recv_slots: 16_000,
                    send_slots: 400,
                    ..RingConfig::default()
                },
                4096
            )
            .is_err()
        );
        assert!(
            Shape::of(
                &RingConfig {
                    slot_len: u32::MAX,
                    ..RingConfig::default()
                },
                4096
            )
            .is_err()
        );
        assert!(Shape::of(&RingConfig { files: 0, ..RingConfig::default() }, 4096).is_err());
    }
}
