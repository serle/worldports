//! `PROCMAP_QUERY` on the process's own `/proc/self/maps`: the area an address lies in.

use std::{fs::File, io, os::fd::AsRawFd};

use super::check;
use worldports::{Prot, Vma};

/// `PROCMAP_QUERY`: `_IOWR('f', 17, struct procmap_query)`.
const PROCMAP_QUERY: libc::Ioctl = 0xC068_6611;
/// `PROCMAP_QUERY_VMA_READABLE`, `_WRITABLE`, `_EXECUTABLE` and `_SHARED`.
const READABLE: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const EXECUTABLE: u64 = 1 << 2;
const SHARED: u64 = 1 << 3;

/// `struct procmap_query`.
#[repr(C)]
#[derive(Default)]
struct ProcmapQuery {
    size: u64,
    query_flags: u64,
    query_addr: u64,
    vma_start: u64,
    vma_end: u64,
    vma_flags: u64,
    vma_page_size: u64,
    vma_offset: u64,
    inode: u64,
    dev_major: u32,
    dev_minor: u32,
    vma_name_size: u32,
    build_id_size: u32,
    vma_name_addr: u64,
    build_id_addr: u64,
}

const _: () = assert!(size_of::<ProcmapQuery>() == 104);

/// The area `addr` lies in; `None` when nothing is mapped there.
pub(crate) fn procmap_query(addr: usize) -> io::Result<Option<Vma>> {
    // Opened for each call: a descriptor kept across a `fork` would answer for the parent.
    let maps = File::open("/proc/self/maps")?;
    let mut arg = ProcmapQuery {
        size: size_of::<ProcmapQuery>() as u64,
        query_addr: addr as u64,
        ..ProcmapQuery::default()
    };
    // SAFETY: `maps` is this process's `/proc/self/maps`, whose `PROCMAP_QUERY` reads and writes
    // `arg`, its size set; with no name or build id asked for it writes nothing past it.
    match check(unsafe { libc::ioctl(maps.as_raw_fd(), PROCMAP_QUERY, &raw mut arg) }) {
        Ok(_) => {}
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
        Err(e) => return Err(e),
    }
    let size = |n: u64| usize::try_from(n).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW));
    let mut area = Vma::default();
    area.range = size(arg.vma_start)?..size(arg.vma_end)?;
    for (flag, allows) in [(READABLE, Prot::READ), (WRITABLE, Prot::WRITE), (EXECUTABLE, Prot::EXEC)] {
        if arg.vma_flags & flag != 0 {
            area.prot = area.prot.union(allows);
        }
    }
    area.shared = arg.vma_flags & SHARED != 0;
    area.page_size = size(arg.vma_page_size)?;
    (area.offset, area.inode) = (arg.vma_offset, arg.inode);
    Ok(Some(area))
}
