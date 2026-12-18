//! The case of the address space's areas: what lies at an address.

use std::format;

use super::{Breach, case::Case};
use crate::world::{Fs as _, MapFlags, Mapping as _, MemfdFlags, Os as _, Prot, Vma, World};

const QUERY: &str = "os.procmap_query";

/// Checks that [`Os::procmap_query`](crate::Os::procmap_query) answers the area an address lies in.
///
/// A private mapping and a shared one of a file answer their bounds, access, page size and file
/// offset; an address where nothing is mapped answers `None`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn vma_at_an_address<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("vma_at_an_address", w.clock()), w.os());
    let page = os.page_size().get();
    let own = case.setup("os.mmap_anon", os.mmap_anon(2 * page, Prot::READ_WRITE, MapFlags::PRIVATE))?;
    let start = own.as_ptr().addr();
    let area = case.setup(QUERY, os.procmap_query(start + page + 1))?;
    let holds = |a: &Vma, at: usize, len: usize| a.range.start <= at && at + len <= a.range.end;
    case.ensure(
        area.as_ref()
            .is_some_and(|a| holds(a, start, 2 * page) && a.prot == Prot::READ_WRITE && !a.shared && a.page_size == page),
        QUERY,
        || format!("answered {area:x?} for a private mapping of two pages at {start:#x}"),
    )?;
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-vma", MemfdFlags::CLOEXEC))?;
    case.setup("fs.set_len", w.fs().set_len(&fd, 2 * page as u64))?;
    let shared = case.setup("os.mmap_file", os.mmap_file(&fd, page as u64, page, Prot::READ, MapFlags::SHARED))?;
    let start = shared.as_ptr().addr();
    let area = case.setup(QUERY, os.procmap_query(start))?;
    case.ensure(
        area.as_ref()
            .is_some_and(|a| holds(a, start, page) && a.prot == Prot::READ && a.shared && a.inode != 0 && a.offset + (start - a.range.start) as u64 == page as u64),
        QUERY,
        || format!("answered {area:x?} for a shared, read-only mapping of a file's second page at {start:#x}"),
    )?;
    let nothing = case.setup(QUERY, os.procmap_query(0))?;
    case.ensure(nothing.is_none(), QUERY, || format!("answered {nothing:x?} for address 0, where nothing is mapped"))
}
