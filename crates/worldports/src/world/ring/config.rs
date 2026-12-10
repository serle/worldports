//! A ring's shape, [`RingConfig`], and what it holds now, [`RingStats`].

use core::time::Duration;

#[cfg(doc)]
use super::RingIdentity;

/// A ring's shape: its submission queue, its two pools of slots, its fixed-file table, its entry
/// size, and how long its drop waits for the kernel.
///
/// A program writes the fields it cares about and takes the rest from the default:
///
/// ```
/// use worldports::RingConfig;
///
/// let cfg = RingConfig { entries: 64, recv_slots: 32, send_slots: 8, ..RingConfig::default() };
/// assert_eq!((cfg.slot_len, cfg.files), (4096, 64));
/// ```
///
/// With the `serde` feature it is read from YAML, key for key:
///
/// ```yaml
/// entries: 64
/// recv_slots: 32
/// send_slots: 8
/// slot_len: 4096
/// files: 16
/// big_entries: false
/// drop_within: 250ms
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct RingConfig {
    /// The submission queue's depth: how many operations may be pushed between submits. 256.
    pub entries: u32,
    /// The setup's receive pool: slots the kernel picks from, one per received message. 64.
    pub recv_slots: u32,
    /// The send pool: slots lent to the program to fill. 64.
    pub send_slots: u32,
    /// Each slot's length in bytes, rounded up to the page size. 4096.
    pub slot_len: u32,
    /// The fixed files the program registers, and as many again for the sockets the ring
    /// accepts. 64.
    pub files: u32,
    /// 128-byte submissions and 32-byte completions, which the NVMe operations need. `false`.
    pub big_entries: bool,
    /// How long the ring's drop waits for the kernel to finish with its slots. 1 s.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "crate::world::processes::duration_text"))]
    pub drop_within: Duration,
}

impl RingConfig {
    /// The drop's bound when none is given: one second.
    pub const DROP_WITHIN: Duration = Duration::from_secs(1);
}

impl Default for RingConfig {
    fn default() -> Self {
        Self {
            entries: 256,
            recv_slots: 64,
            send_slots: 64,
            slot_len: 4096,
            files: 64,
            big_entries: false,
            drop_within: Self::DROP_WITHIN,
        }
    }
}

/// What a ring holds now: its operations, lent slots, closing entries and dropped claims.
///
/// A world fills the dropped claims from [`RingIdentity::lost_slots`] and
/// [`RingIdentity::lost_fixed_files`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RingStats {
    /// Operations the kernel holds: pushed, and not yet finally completed.
    pub in_flight: u32,
    /// Slots the program holds, as claims or through a completion.
    pub lent: u32,
    /// Table entries unregistered and not yet emptied, the stuck ones included.
    pub closing: u32,
    /// Of those, the entries whose empty-out the kernel refused: kept, with their descriptors,
    /// until the ring drops.
    pub stuck_entries: u32,
    /// `Slot` claims dropped in this process.
    pub lost_slots: u64,
    /// `FixedFile` claims dropped in this process.
    pub lost_fixed_files: u64,
}
