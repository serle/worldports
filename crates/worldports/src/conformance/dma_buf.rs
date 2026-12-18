//! The cases of a dma-buf over a memfd's pages: one range, and a list.

use std::{format, io, ops::Range, vec, vec::Vec};

use super::{Breach, case::Case};
use crate::{DescriptorKind, DmaBuf, EventfdFlags, Fs, MapFlags, Mapping, MemfdFlags, Os, Prot, Seals, UdmabufRefusal, World};

const CREATE: &str = "os.udmabuf_create";
const LIST: &str = "os.udmabuf_create_list";
const KIND: &str = "os.descriptor_kind";

/// Where the `udmabuf` module tells its size limit, in MiB.
const LIMIT: &str = "/sys/module/udmabuf/parameters/size_limit_mb";

/// Checks `udmabuf_create` over a memfd of four pages.
///
/// Refused with `EINVAL` before the memfd is sealed against shrinking, and after it for a range
/// that is not whole pages, empty, or past the file's end. Made over two pages sealed: a
/// dma-buf of their size, whose mapping shows a byte written through the memfd's. Where the
/// world's files show the module's size limit, a memfd one page larger is refused `EINVAL`.
///
/// A world whose program may not open the device (`EACCES`, `EPERM`) or whose kernel has none
/// (`ENOENT`) passes at the first call: the case then checks nothing more.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn udmabuf_over_memfd<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("udmabuf_over_memfd", w.clock()), w.os());
    let page = os.page_size().get();
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-udmabuf", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING))?;
    case.setup("fs.set_len", w.fs().set_len(&fd, 4 * page as u64))?;
    match case.served(CREATE, os.udmabuf_create(&fd, 0..page))? {
        Err(e) if matches!(e.raw_os_error(), Some(libc_code::EACCES | libc_code::EPERM | libc_code::ENOENT)) => return Ok(()),
        answer => refused(&case, answer, "a memfd not sealed against shrinking")?,
    }
    case.setup("os.add_seals", os.add_seals(&fd, Seals::SHRINK))?;
    let wrong: [(Range<usize>, &str); 3] = [
        (0..page + 1, "a range not of whole pages"),
        (page..page, "an empty range"),
        (0..5 * page, "a range past the file's end"),
    ];
    for (range, what) in wrong {
        refused(&case, os.udmabuf_create(&fd, range), what)?;
    }
    let buf = case.setup(CREATE, os.udmabuf_create(&fd, page..3 * page))?;
    case.ensure(buf.size() == 2 * page, CREATE, || format!("made a dma-buf of {} bytes over two pages of {page}", buf.size()))?;
    shares_pages(w, &case, &fd, &buf, page)?;
    drop(buf);
    over_the_limit(w, &case, &fd, page)
}

/// The three codes `udmabuf_create`'s tests compare with, as `errno` numbers.
mod libc_code {
    pub(super) const EPERM: i32 = 1;
    pub(super) const ENOENT: i32 = 2;
    pub(super) const EACCES: i32 = 13;
    pub(super) const EINVAL: i32 = 22;
}

/// Ensures `answer` is `EINVAL`, for `what`.
fn refused<T, C: crate::Clock>(case: &Case<C>, answer: io::Result<T>, what: &str) -> Result<(), Breach> {
    match answer {
        Err(e) if e.raw_os_error() == Some(libc_code::EINVAL) => Ok(()),
        Err(e) => Err(case.breach(CREATE, format!("refused {what} with {e:?}, not `EINVAL`"))),
        Ok(_) => Err(case.breach(CREATE, format!("made a dma-buf of {what}"))),
    }
}

/// Ensures a byte written through a mapping of the memfd's second page is read through a
/// mapping of the dma-buf, whose first page it is.
#[expect(unsafe_code, reason = "one byte written and read through two mappings the case made")]
fn shares_pages<W: World>(w: &W, case: &Case<W::Clock>, fd: &<W::Os as Os>::Fd, buf: &DmaBuf<<W::Os as Os>::Fd>, page: usize) -> Result<(), Breach> {
    let os = w.os();
    let file = case.setup("os.mmap_file", os.mmap_file(fd, page as u64, page, Prot::READ_WRITE, MapFlags::SHARED))?;
    let seen = case.setup("os.mmap_file", os.mmap_file(buf, 0, page, Prot::READ, MapFlags::SHARED))?;
    // Offset 7 is inside both mappings, which are a page long.
    let (to, from) = (file.as_ptr().wrapping_add(7), seen.as_ptr().wrapping_add(7));
    // SAFETY: `to` is a byte of the case's writable mapping, which no Rust reference points into.
    unsafe { to.write_volatile(0x5a) };
    // SAFETY: `from` is a byte of the case's readable mapping, which no Rust reference points into.
    let read = unsafe { from.read_volatile() };
    case.ensure(read == 0x5a, CREATE, || format!("a byte written through the memfd reads {read:#x} through the dma-buf, not 0x5a"))
}

/// Where the module's limit is in the world's files: ensures a dma-buf one page past it is
/// refused `EINVAL`, over a memfd grown to hold it, so that nothing else refuses it.
fn over_the_limit<W: World>(w: &W, case: &Case<W::Clock>, fd: &<W::Os as Os>::Fd, page: usize) -> Result<(), Breach> {
    let Some(mib) = w.fs().read_to_string(LIMIT).ok().and_then(|s| s.trim().parse::<usize>().ok()) else {
        return Ok(());
    };
    let past = mib * (1 << 20) + page;
    case.setup("fs.set_len", w.fs().set_len(fd, past as u64))?;
    refused(case, w.os().udmabuf_create(fd, 0..past), &format!("{past} bytes, past the module's limit of {mib} MiB"))
}

/// Checks `udmabuf_create_list` over a memfd of four pages.
///
/// Refused before the kernel is asked, with the [`UdmabufRefusal`] inside an `InvalidInput`: a
/// memfd not sealed against shrinking, then (sealed) a range not of whole pages, a list of no
/// ranges, and one more range than the module's `list_limit`. Made over two separate pages: a
/// dma-buf of their size.
///
/// A world whose kernel has no `udmabuf` module (`udmabuf_limits` answers `ENOENT`) or whose
/// program may not open the device passes once the refusals are checked.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn udmabuf_list<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("udmabuf_list", w.clock()), w.os());
    let page = os.page_size().get();
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-udmabuf-list", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING))?;
    case.setup("fs.set_len", w.fs().set_len(&fd, 4 * page as u64))?;
    let unsealed = case.served(LIST, os.udmabuf_create_list(&[(&fd, 0..page)]))?;
    refused_for(&case, unsealed, &UdmabufRefusal::NotShrinkSealed { at: 0 })?;
    case.setup("os.add_seals", os.add_seals(&fd, Seals::SHRINK))?;
    refused_for(
        &case,
        os.udmabuf_create_list(&[(&fd, 0..page), (&fd, page..2 * page + 1)]),
        &UdmabufRefusal::Unaligned {
            at: 1,
            range: page..2 * page + 1,
            page,
        },
    )?;
    refused_for(&case, os.udmabuf_create_list(&[]), &UdmabufRefusal::Empty)?;
    let limits = match case.served("os.udmabuf_limits", os.udmabuf_limits())? {
        Ok(limits) => limits,
        Err(e) if e.raw_os_error() == Some(libc_code::ENOENT) => return Ok(()),
        Err(e) => return Err(case.breach("os.udmabuf_limits", format!("answered {e:?} for a loaded module"))),
    };
    let count = limits.list_limit as usize + 1;
    let many: Vec<_> = vec![(&fd, 0..page); count];
    refused_for(&case, os.udmabuf_create_list(&many), &UdmabufRefusal::TooMany { count, limit: limits.list_limit })?;
    match os.udmabuf_create_list(&[(&fd, 0..page), (&fd, 2 * page..3 * page)]) {
        Err(e) if matches!(e.raw_os_error(), Some(libc_code::EACCES | libc_code::EPERM | libc_code::ENOENT)) => Ok(()),
        made => {
            let buf = case.setup(LIST, made)?;
            case.ensure(buf.size() == 2 * page, LIST, || format!("made a dma-buf of {} bytes over two pages of {page}", buf.size()))
        }
    }
}

/// Ensures `answer` is `InvalidInput` carrying `why`.
fn refused_for<T, C: crate::Clock>(case: &Case<C>, answer: io::Result<T>, why: &UdmabufRefusal) -> Result<(), Breach> {
    match answer {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput && e.get_ref().and_then(|inner| inner.downcast_ref::<UdmabufRefusal>()) == Some(why) => Ok(()),
        Err(e) => Err(case.breach(LIST, format!("refused with {e:?}, not `{why}`"))),
        Ok(_) => Err(case.breach(LIST, format!("made a dma-buf where it is refused: {why}"))),
    }
}

/// Checks `descriptor_kind` on a memfd, an eventfd and a dma-buf.
///
/// A memfd sealed against growing reads as a memfd with that seal; an eventfd as something else,
/// named `anon_inode:[eventfd]`; a dma-buf of two of the memfd's pages as a dma-buf, where the
/// world lets the program make one (`udmabuf_create` answering `EACCES`, `EPERM` or `ENOENT` ends
/// the case there).
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn descriptor_kinds<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("descriptor_kinds", w.clock()), w.os());
    let page = os.page_size().get();
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-kind", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING))?;
    case.setup("fs.set_len", w.fs().set_len(&fd, 2 * page as u64))?;
    case.setup("os.add_seals", os.add_seals(&fd, Seals::SHRINK | Seals::GROW))?;
    let memfd = case.setup(KIND, os.descriptor_kind(&fd))?;
    case.ensure(matches!(&memfd, DescriptorKind::Memfd { seals } if *seals == Seals::SHRINK | Seals::GROW), KIND, || {
        format!("read a memfd sealed against shrinking and growing as {memfd:?}")
    })?;
    let event = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    let other = case.setup(KIND, os.descriptor_kind(&event))?;
    case.ensure(matches!(&other, DescriptorKind::Other { path } if path.as_os_str() == "anon_inode:[eventfd]"), KIND, || {
        format!("read an eventfd as {other:?}")
    })?;
    match os.udmabuf_create(&fd, 0..2 * page) {
        Err(e) if matches!(e.raw_os_error(), Some(libc_code::EACCES | libc_code::EPERM | libc_code::ENOENT)) => Ok(()),
        made => {
            let buf = case.setup(CREATE, made)?;
            let kind = case.setup(KIND, os.descriptor_kind(&buf))?;
            case.ensure(kind == DescriptorKind::DmaBuf, KIND, || format!("read a dma-buf as {kind:?}"))
        }
    }
}
