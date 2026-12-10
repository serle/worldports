//! The advice `Os` gives the kernel about pages: `madvise(2)`'s [`Advice`], and for
//! `process_madvise(2)` the [`ProcessAdvice`] that keeps contents and the [`DiscardAdvice`]
//! that discards them, which only the `unsafe` call takes.
//!
//! Design: .notes/design/WORLDPORTS.md §02

/// An advice `Os::madvise` gives (`madvise(2)`'s `advice`).
///
/// The advice whose errors differ in class have their own methods (`madvise_populate`,
/// `madvise_hugepage`, `madvise_collapse`, `madvise_guard_install`), so they are not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Advice {
    /// `MADV_NORMAL`.
    Normal,
    /// `MADV_RANDOM`.
    Random,
    /// `MADV_SEQUENTIAL`.
    Sequential,
    /// `MADV_WILLNEED`.
    WillNeed,
    /// `MADV_DONTNEED`: the pages are dropped; the next touch reads zeroes (anonymous memory).
    DontNeed,
    /// `MADV_DONTNEED_LOCKED`: as `DontNeed`, locked pages too.
    DontNeedLocked,
    /// `MADV_FREE`.
    Free,
    /// `MADV_REMOVE`: free the backing store of a shared mapping.
    Remove,
    /// `MADV_DONTFORK`: absent in a forked child.
    DontFork,
    /// `MADV_DOFORK`.
    DoFork,
    /// `MADV_WIPEONFORK`: zeroes in a forked child.
    WipeOnFork,
    /// `MADV_KEEPONFORK`.
    KeepOnFork,
    /// `MADV_DONTDUMP`.
    DontDump,
    /// `MADV_DODUMP`.
    DoDump,
    /// `MADV_MERGEABLE`: KSM may merge it.
    Mergeable,
    /// `MADV_UNMERGEABLE`.
    Unmergeable,
    /// `MADV_NOHUGEPAGE`.
    NoHugePage,
    /// `MADV_COLD`.
    Cold,
    /// `MADV_PAGEOUT`.
    PageOut,
    /// `MADV_GUARD_REMOVE`.
    GuardRemove,
}

impl Advice {
    /// Returns the kernel's value.
    #[must_use]
    pub const fn bits(self) -> i32 {
        match self {
            Self::Normal => 0,
            Self::Random => 1,
            Self::Sequential => 2,
            Self::WillNeed => 3,
            Self::DontNeed => 4,
            Self::DontNeedLocked => MADV_DONTNEED_LOCKED,
            Self::Free => 8,
            Self::Remove => 9,
            Self::DontFork => 10,
            Self::DoFork => 11,
            Self::WipeOnFork => 0x12,
            Self::KeepOnFork => 0x13,
            Self::DontDump => 0x10,
            Self::DoDump => 0x11,
            Self::Mergeable => 12,
            Self::Unmergeable => 13,
            Self::NoHugePage => 15,
            Self::Cold => 0x14,
            Self::PageOut => 0x15,
            Self::GuardRemove => 103,
        }
    }
}

/// An advice [`Os::process_madvise`](super::Os::process_madvise) gives any process: each changes
/// how the kernel holds the pages, never what they read, so it is safe on any range.
///
/// These are the advice kinds `process_madvise(2)` takes for another process. The kinds that
/// discard the pages' contents are [`DiscardAdvice`], given only by the `unsafe`
/// [`Os::process_madvise_discard`](super::Os::process_madvise_discard).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProcessAdvice {
    /// `MADV_WILLNEED`: reads the pages in ahead of use.
    WillNeed,
    /// `MADV_COLD`: makes the pages the first to reclaim.
    Cold,
    /// `MADV_PAGEOUT`: reclaims the pages now (written to swap or their file, never lost).
    PageOut,
    /// `MADV_COLLAPSE`: collapses the pages into transparent huge pages, contents kept.
    Collapse,
}

impl ProcessAdvice {
    /// Returns the kernel's value.
    #[must_use]
    pub const fn bits(self) -> i32 {
        match self {
            Self::WillNeed => 3,
            Self::Cold => 0x14,
            Self::PageOut => 0x15,
            Self::Collapse => MADV_COLLAPSE,
        }
    }
}

/// An advice that discards the pages' contents, given by the `unsafe`
/// [`Os::process_madvise_discard`](super::Os::process_madvise_discard): afterwards an anonymous
/// page reads zeroes and a file page reads the file.
///
/// `process_madvise(2)` takes these only for the calling process (Linux 6.13), so they can only
/// change the caller's own memory, which is why the call is `unsafe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DiscardAdvice {
    /// `MADV_DONTNEED`: drops the pages now.
    DontNeed,
    /// `MADV_DONTNEED_LOCKED`: drops the pages now, locked ones too.
    DontNeedLocked,
    /// `MADV_FREE`: lets the kernel drop the pages when memory is short; a write before then keeps
    /// them.
    Free,
    /// `MADV_REMOVE`: frees the backing store of a shared mapping's pages.
    Remove,
}

impl DiscardAdvice {
    /// Returns the kernel's value.
    #[must_use]
    pub const fn bits(self) -> i32 {
        match self {
            Self::DontNeed => 4,
            Self::DontNeedLocked => MADV_DONTNEED_LOCKED,
            Self::Free => 8,
            Self::Remove => 9,
        }
    }
}

/// `MADV_DONTNEED_LOCKED` (Linux 5.18), which `libc` does not name.
const MADV_DONTNEED_LOCKED: i32 = 24;

/// `MADV_COLLAPSE` (Linux 6.1).
const MADV_COLLAPSE: i32 = 25;
