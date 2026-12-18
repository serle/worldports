//! Memory a test maps itself and hands to `Net::xdp_umem_over`: ordinary pages, and huge pages
//! where the machine's pool has free ones.

use std::fs;

use worldports::{MapFlags, Prot, prelude::*};
use worldports_host::{Host, LibcMapping};

/// The pages a mapping is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pages {
    /// The machine's ordinary pages.
    Base,
    /// 2 MiB pages of the huge-page pool.
    Huge2M,
    /// 1 GiB pages of the huge-page pool.
    Huge1G,
}

impl Pages {
    /// Every kind, the ordinary one first.
    pub(crate) const ALL: [Self; 3] = [Self::Base, Self::Huge2M, Self::Huge1G];

    /// One page's size in bytes.
    pub(crate) fn bytes(self) -> usize {
        match self {
            Self::Base => Host.os().page_size().get(),
            Self::Huge2M => 1 << 21,
            Self::Huge1G => 1 << 30,
        }
    }

    /// How many pages of this size the machine's pool has free, as the kernel says now.
    fn free(self) -> Result<u64, String> {
        let file = format!("/sys/kernel/mm/hugepages/hugepages-{}kB/free_hugepages", self.bytes() / 1024);
        let text = fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
        text.trim().parse().map_err(|e| format!("{file} holds {text:?}: {e}"))
    }

    /// A private, anonymous, readable and writable mapping of at least `len` bytes in these
    /// pages, or why there is none: the reason a case over it is not run.
    pub(crate) fn map(self, len: usize) -> Result<LibcMapping, String> {
        let len = len.next_multiple_of(self.bytes());
        let flags = match self {
            Self::Base => MapFlags::PRIVATE | MapFlags::POPULATE,
            Self::Huge2M => (MapFlags::PRIVATE | MapFlags::POPULATE).huge_shift(21),
            Self::Huge1G => (MapFlags::PRIVATE | MapFlags::POPULATE).huge_shift(30),
        };
        if self != Self::Base {
            let (free, needed) = (self.free()?, (len / self.bytes()) as u64);
            if free < needed {
                return Err(format!("the pool has {free} free {self:?} pages, and the mapping needs {needed}"));
            }
        }
        Host.os().mmap_anon(len, Prot::READ_WRITE, flags).map_err(|e| format!("mapping {len:#x} bytes of {self:?} pages: {e}"))
    }
}
