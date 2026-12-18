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
/// buffers: 0
/// drop_within: 250ms
/// sq_poll:
///   idle: 2ms
///   cpu: 3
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
    /// Entries of the buffer table for the caller's own ranges
    /// ([`Os::ring_register_buffer`](crate::Os::ring_register_buffer)): with every pool's slots,
    /// at most 16,384, the kernel's table. 0.
    pub buffers: u32,
    /// How long the ring's drop waits for the kernel to finish with its slots. 1 s.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "crate::world::processes::duration_text"))]
    pub drop_within: Duration,
    /// A kernel thread that takes the ring's submissions itself, so a push is seen with no
    /// system call while the thread is awake. `None`: the program's submits hand them over.
    pub sq_poll: Option<SqPoll>,
}

/// A ring's submission thread (`IORING_SETUP_SQPOLL`): a kernel thread that takes each entry as
/// it is pushed.
///
/// The thread polls the submission queue, and sleeps once it has found nothing for `idle`; a
/// submit or a wait then wakes it with one system call. A program still submits after it pushes:
/// the submit is what sees a sleeping thread, and makes no system call while the thread is awake.
///
/// It costs a processor while awake. Pinning it (`cpu`) keeps it off the program's own cores. A
/// single-issuer ring cannot have one: the kernel refuses deferred completion work with it.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::{RingConfig, SqPoll};
///
/// let cfg = RingConfig { sq_poll: Some(SqPoll { idle: Duration::from_millis(2), cpu: Some(3) }), ..RingConfig::default() };
/// assert_eq!(cfg.sq_poll.map(|p| p.idle.as_millis()), Some(2));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct SqPoll {
    /// How long the thread polls an empty queue before it sleeps, in whole milliseconds (the
    /// kernel's unit; less than 1 ms is 1 ms). 1 s.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "crate::world::processes::duration_text"))]
    pub idle: Duration,
    /// The processor the thread runs on (`IORING_SETUP_SQ_AFF`); `None` lets the scheduler place
    /// it.
    pub cpu: Option<u32>,
}

impl Default for SqPoll {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(1),
            cpu: None,
        }
    }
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
            buffers: 0,
            drop_within: Self::DROP_WITHIN,
            sq_poll: None,
        }
    }
}

/// What a ring holds now: its operations, lent slots, closing entries, the caller's registered
/// ranges and dropped claims.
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
    /// The caller's ranges registered in the buffer table.
    pub buffers: u32,
    /// Fixed reads and writes of the caller's ranges pushed and not yet finally completed.
    pub fixed_in_flight: u32,
    /// The caller's entries given back whose pages the kernel has not yet said it unpinned: each
    /// still holds its `RLIMIT_MEMLOCK` charge, and its index is not handed out again until the
    /// ring reaps the kernel's word (any `ring_next` or wait reaps it). A word the kernel drops
    /// (a completion queue overflowing when the kernel cannot allocate) leaves its entry counted
    /// here, and its index unused, for the ring's life.
    pub unpinning: u32,
    /// `BufferIndex` claims dropped in this process.
    pub lost_buffers: u64,
}
