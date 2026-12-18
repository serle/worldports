//! `UdmabufLimits` and `UdmabufRefusal`: the `udmabuf` module's limits, and what a list of
//! ranges is refused for before the kernel is asked.

use core::ops::Range;

use thiserror::Error;

use super::Seals;

/// The `udmabuf` module's limits (`/sys/module/udmabuf/parameters/`), which the machine's owner
/// may set at load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UdmabufLimits {
    /// The most bytes one dma-buf holds (`size_limit_mb`, in bytes).
    pub size_limit: u64,
    /// The most ranges one list holds (`list_limit`).
    pub list_limit: u32,
}

/// Why a list of ranges was refused before the kernel was asked; carried inside an
/// `InvalidInput` [`io::Error`](std::io::Error), so a caller reads it with `get_ref` and
/// `downcast_ref`.
///
/// ```
/// use worldports::{Seals, UdmabufLimits, UdmabufRefusal};
///
/// let limits = UdmabufLimits { size_limit: 64 << 20, list_limit: 1024 };
/// let unsealed = UdmabufRefusal::check(4096, Some(limits), [(Seals::empty(), 0..4096)]);
/// assert_eq!(unsealed, Err(UdmabufRefusal::NotShrinkSealed { at: 0 }));
/// let sealed = UdmabufRefusal::check(4096, Some(limits), [(Seals::SHRINK, 0..8192), (Seals::SHRINK, 4096..8192)]);
/// assert_eq!(sealed, Ok(12288));
/// ```
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum UdmabufRefusal {
    /// A list of no ranges.
    #[error("a udmabuf list of no ranges")]
    Empty,
    /// The memfd of range `at` is not sealed against shrinking (`F_SEAL_SHRINK`), which the
    /// kernel requires so the pages stay.
    #[error("the memfd of range {at} is not sealed against shrinking")]
    NotShrinkSealed {
        /// The range's place in the list.
        at: usize,
    },
    /// The memfd of range `at` is sealed against writing (`F_SEAL_WRITE` or
    /// `F_SEAL_FUTURE_WRITE`), which the kernel refuses.
    #[error("the memfd of range {at} is sealed against writing")]
    WriteSealed {
        /// The range's place in the list.
        at: usize,
    },
    /// Range `at` is empty or not of whole pages.
    #[error("range {at} ({range:?}) is empty or not of whole pages of {page} bytes")]
    Unaligned {
        /// The range's place in the list.
        at: usize,
        /// The range.
        range: Range<usize>,
        /// The page size.
        page: usize,
    },
    /// More ranges than the module's `list_limit`.
    #[error("{count} ranges, past the module's limit of {limit}")]
    TooMany {
        /// The ranges asked for.
        count: usize,
        /// The module's limit.
        limit: u32,
    },
    /// More bytes than the module's `size_limit_mb`.
    #[error("{bytes} bytes, past the module's limit of {limit}")]
    TooLarge {
        /// The bytes asked for.
        bytes: u64,
        /// The module's limit, in bytes.
        limit: u64,
    },
}

impl UdmabufRefusal {
    /// Checks a list of ranges, each with its memfd's seals, against what the kernel refuses:
    /// answers the dma-buf's size, or the first refusal. Without `limits` (the module's
    /// parameters unreadable) the limits are left to the kernel.
    ///
    /// # Errors
    /// The first refusal, in the order of the variants: empty, then each range's seals and
    /// alignment in turn, then the limits.
    pub fn check(page: usize, limits: Option<UdmabufLimits>, ranges: impl IntoIterator<Item = (Seals, Range<usize>)>) -> Result<u64, Self> {
        let (mut count, mut bytes) = (0usize, 0u64);
        for (at, (seals, range)) in ranges.into_iter().enumerate() {
            if !seals.contains(Seals::SHRINK) {
                return Err(Self::NotShrinkSealed { at });
            }
            if seals.intersects(Seals::WRITE | Seals::FUTURE_WRITE) {
                return Err(Self::WriteSealed { at });
            }
            if range.is_empty() || !range.start.is_multiple_of(page) || !range.end.is_multiple_of(page) {
                return Err(Self::Unaligned { at, range, page });
            }
            count += 1;
            bytes = bytes.saturating_add((range.end - range.start) as u64);
        }
        if count == 0 {
            return Err(Self::Empty);
        }
        if let Some(limits) = limits {
            if count > limits.list_limit as usize {
                return Err(Self::TooMany { count, limit: limits.list_limit });
            }
            if bytes > limits.size_limit {
                return Err(Self::TooLarge { bytes, limit: limits.size_limit });
            }
        }
        Ok(bytes)
    }
}
