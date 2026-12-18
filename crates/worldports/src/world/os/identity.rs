//! `ProcessIdentity`: which process a pidfd names, as a value two processes can compare; and
//! `Pins`: the process's pinned and locked memory against its limit.

use core::fmt;

use super::Rlimit;

/// Which process a pidfd names: its inode on the kernel's pidfs, which no other process gets for
/// as long as the system runs.
///
/// A pid is reused once its process is reaped, so a pid read in the past may name another
/// process now; an identity never does. Two pidfds of one process answer equal identities, and a
/// process that forked has a child of another identity, which is how a release check tells a
/// forked child from the process that made a resource.
///
/// ```
/// use worldports::ProcessIdentity;
///
/// let parent = ProcessIdentity::new(4242);
/// assert_eq!(parent, ProcessIdentity::new(4242));
/// assert_ne!(parent, ProcessIdentity::new(4243));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcessIdentity(u64);

impl ProcessIdentity {
    /// Returns the identity of the process whose pidfs inode is `inode`.
    #[must_use]
    pub const fn new(inode: u64) -> Self {
        Self(inode)
    }

    /// Returns the process's pidfs inode.
    #[must_use]
    pub const fn inode(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for ProcessIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProcessIdentity({})", self.0)
    }
}

/// The process's pinned and locked memory, in bytes, and its `RLIMIT_MEMLOCK`.
///
/// `pinned` is the process's `pinned_vm` (`VmPin` in `/proc/self/status`), `locked` its
/// `locked_vm` (`VmLck`). Each subsystem charges one counter and checks that counter alone
/// against `limit.soft`, unless the process has `CAP_IPC_LOCK`:
///
/// | who pins | charged to and checked against |
/// |---|---|
/// | RDMA registrations | `pinned_vm` |
/// | VFIO type 1 maps, `mlock` and friends | `locked_vm` |
/// | `io_uring` registered buffers, IOMMUFD maps | the *user's* locked memory, shared by every process of the uid; mirrored in `pinned_vm` (IOMMUFD's `IOMMU_OPTION_RLIMIT_MODE` 1, set with privilege, switches it to the process's `locked_vm`) |
///
/// No subsystem checks `pinned + locked`, and the per-user checks count other processes of the
/// same user, which this read cannot see.
///
/// ```
/// use worldports::{Pins, Rlimit};
///
/// let pins = Pins { pinned: 2 << 20, locked: 0, limit: Rlimit { soft: Some(8 << 20), hard: Some(8 << 20) } };
/// assert_eq!(pins.room(), Some(6 << 20));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pins {
    /// Bytes pinned for devices (`VmPin`).
    pub pinned: u64,
    /// Bytes locked in memory (`VmLck`).
    pub locked: u64,
    /// `RLIMIT_MEMLOCK`.
    pub limit: Rlimit,
}

impl Pins {
    /// Returns the bytes the soft limit has left past what this process has pinned and locked
    /// together, `None` when the limit is infinite: a per-process heuristic, the most any one
    /// subsystem can still take only when nothing else of the user's holds `io_uring` pins. A
    /// pin can be refused with room left (another process's `io_uring` buffers), and granted
    /// past it (the two counters are checked apart).
    #[must_use]
    pub const fn room(&self) -> Option<u64> {
        match self.limit.soft {
            Some(soft) => Some(soft.saturating_sub(self.pinned).saturating_sub(self.locked)),
            None => None,
        }
    }
}
