//! A descriptor's status flags, as `fcntl_getfl` answers them and `fcntl_setfl` changes one, and
//! an eventfd's flags.

use crate::world::flags::flag_set;

/// How an open file description was opened for: its access mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccessMode {
    /// `O_RDONLY`.
    ReadOnly,
    /// `O_WRONLY`.
    WriteOnly,
    /// `O_RDWR`.
    ReadWrite,
    /// `O_PATH`: a location only, no reads or writes.
    Path,
}

flag_set! {
    /// An open file description's status flags (`fcntl(2)` `F_GETFL`), with its access mode
    /// ([`StatusFlags::access`]).
    ///
    /// The bits are this crate's own, not the kernel's: `O_DIRECT`'s value differs between
    /// architectures.
    #[derive(Default)]
    StatusFlags(u32) {
        /// Reads and writes never wait (`O_NONBLOCK`).
        NONBLOCK = 1;
        /// Every write goes to the end (`O_APPEND`).
        APPEND = 2;
        /// Transfers bypass the page cache (`O_DIRECT`).
        DIRECT = 4;
        /// Each write waits for its data to be durable (`O_DSYNC`).
        DSYNC = 8;
        /// Each write waits for its data and metadata to be durable (`O_SYNC`).
        SYNC = 16;
        /// Reads do not update the access time (`O_NOATIME`).
        NOATIME = 32;
        /// I/O readiness raises a signal (`O_ASYNC`).
        ASYNC = 64;
    }
}

/// The bits past the named flags that hold the access mode.
const ACCESS_SHIFT: u32 = 30;

impl StatusFlags {
    /// Returns the description's access mode.
    #[must_use]
    pub const fn access(self) -> AccessMode {
        match self.bits() >> ACCESS_SHIFT {
            0 => AccessMode::ReadOnly,
            1 => AccessMode::WriteOnly,
            2 => AccessMode::ReadWrite,
            _ => AccessMode::Path,
        }
    }

    /// Returns these flags with the access mode `access`: for a world building an answer.
    #[must_use]
    pub const fn with_access(self, access: AccessMode) -> Self {
        let mode = match access {
            AccessMode::ReadOnly => 0,
            AccessMode::WriteOnly => 1,
            AccessMode::ReadWrite => 2,
            AccessMode::Path => 3,
        };
        Self::from_bits_truncate(self.bits()).union(Self::from_bits_retain(mode << ACCESS_SHIFT))
    }
}

/// The one status flag `fcntl_setfl` changes: each sound on any descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StatusFlag {
    /// `O_NONBLOCK`.
    NonBlock,
    /// `O_APPEND`.
    Append,
}

flag_set! {
    /// How an eventfd counts (`eventfd(2)`'s flags; it is always non-blocking and close-on-exec).
    #[derive(Default)]
    EventfdFlags(u32) {
        /// A read takes one from the count, not the whole count (`EFD_SEMAPHORE`).
        SEMAPHORE = 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{AccessMode, StatusFlags};

    /// The access mode rides beside the flags and survives `with_access` on any flags.
    #[test]
    fn the_access_mode_rides_beside_the_flags() {
        for access in [AccessMode::ReadOnly, AccessMode::WriteOnly, AccessMode::ReadWrite, AccessMode::Path] {
            let flags = (StatusFlags::NONBLOCK | StatusFlags::APPEND).with_access(access);
            assert_eq!(flags.access(), access);
            assert!(flags.contains(StatusFlags::NONBLOCK | StatusFlags::APPEND));
            assert_eq!(flags.with_access(AccessMode::ReadOnly).access(), AccessMode::ReadOnly);
        }
        assert_eq!(StatusFlags::empty().access(), AccessMode::ReadOnly);
    }
}
