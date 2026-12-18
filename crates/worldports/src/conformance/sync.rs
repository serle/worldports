//! The cases of the fence objects devices share: a dma-buf's fences and CPU bracket, sync files,
//! and a DRM syncobj's timeline.

use std::{format, io, path::PathBuf, time::Duration, vec::Vec};

use super::{Breach, case::Case};
use crate::{CpuAccess, DmaBuf, EventfdFlags, Fs, Interest, MemfdFlags, Os, PollEntry, Seals, SyncAccess, World};

/// The `errno` numbers the cases compare with.
mod code {
    pub(super) const EPERM: i32 = 1;
    pub(super) const ENOENT: i32 = 2;
    pub(super) const EACCES: i32 = 13;
}

/// Whether `e` says the program may not reach a device, or the machine has none: a world whose
/// program cannot open the device passes a case at its first call.
fn out_of_reach(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(code::EACCES | code::EPERM | code::ENOENT))
}

/// Checks a dma-buf's fences and CPU bracket, over a udmabuf of two pages.
///
/// A descriptor that is not a dma-buf is refused `InvalidInput` by every dma-buf call. A udmabuf
/// reports `udmabuf` as its exporter and its size; a CPU bracket starts and ends; a buffer with no
/// fence exports a sync file already signalled, which imports back, and two such files merge into
/// one that is signalled, with one fence or more. A world whose program cannot open
/// `/dev/udmabuf` passes once the refusals are checked.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn dma_buf_fences<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("dma_buf_fences", w.clock()), w.os());
    let page = os.page_size().get();
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-fences", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING))?;
    case.setup("fs.set_len", w.fs().set_len(&fd, 2 * page as u64))?;
    let not_one = DmaBuf::from_exported(case.setup("os.dup", os.dup(&fd))?, page);
    for (call, answer) in [
        ("os.dma_buf_sync_start", os.dma_buf_sync_start(&not_one, SyncAccess::Read)),
        ("os.dma_buf_export_sync_file", os.dma_buf_export_sync_file(&not_one, SyncAccess::Read).map(drop)),
        ("os.dma_buf_info", os.dma_buf_info(&not_one).map(drop)),
    ] {
        match case.served(call, answer)? {
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
            other => return Err(case.breach(call, format!("answered {other:?} for a memfd named a dma-buf, not `InvalidInput`"))),
        }
    }
    case.setup("os.add_seals", os.add_seals(&fd, Seals::SHRINK))?;
    let buf = match case.served("os.udmabuf_create", os.udmabuf_create(&fd, 0..2 * page))? {
        Err(e) if out_of_reach(&e) => return Ok(()),
        made => case.setup("os.udmabuf_create", made)?,
    };
    let info = case.setup("os.dma_buf_info", os.dma_buf_info(&buf))?;
    case.ensure(info.exporter == "udmabuf" && info.size == 2 * page as u64, "os.dma_buf_info", || {
        format!("reported {info:?} for a udmabuf of {} bytes", 2 * page)
    })?;
    let bracket = case.setup("os.dma_buf_sync_start", CpuAccess::start(os, &buf, SyncAccess::ReadWrite))?;
    case.setup("os.dma_buf_sync_end", bracket.end())?;
    let read = case.setup("os.dma_buf_export_sync_file", os.dma_buf_export_sync_file(&buf, SyncAccess::Read))?;
    let write = case.setup("os.dma_buf_export_sync_file", os.dma_buf_export_sync_file(&buf, SyncAccess::Write))?;
    let signalled = case.setup("os.poll", read.signalled(os))?;
    case.ensure(signalled, "os.dma_buf_export_sync_file", || "exported an unsignalled sync file from a buffer no device touched".into())?;
    case.setup("os.dma_buf_import_sync_file", os.dma_buf_import_sync_file(&buf, &write, SyncAccess::Write))?;
    let merged = case.setup("os.sync_file_merge", os.sync_file_merge(&read, &write, c"case-merged"))?;
    let info = case.setup("os.sync_file_info", os.sync_file_info(&merged))?;
    case.ensure(info.status == 1, "os.sync_file_info", || format!("reported {info:?} for a merge of two signalled files, not status 1"))?;
    let done = case.setup("os.poll_by", merged.wait_by(os, case.after(Duration::from_secs(1))))?;
    case.ensure(done.is_some(), "os.sync_file_merge", || "a merge of two signalled files did not signal".into())
}

/// Checks a DRM syncobj's timeline, on the machine's first render node.
///
/// A node that is not a DRM device is refused `InvalidInput`. A syncobj made unsignalled has not
/// signalled point 1, and a wait for it with a deadline 5 ms ahead answers "not yet". Signalled
/// at 1 and then 2, it reports 2 as its last point, has signalled 2, and refuses 2 again
/// (`InvalidInput`: a timeline only grows). Point 2's sync file is signalled; set as point 3 it
/// signals 3. A second syncobj given point 3 at its point 1 has signalled it. Exported and
/// imported, the syncobj reports the same last point. A world whose program cannot open a
/// render node, or has none, passes once the refusal is checked.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn syncobj_timeline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("syncobj_timeline", w.clock()), w.os());
    match case.served("os.syncobj_create", os.syncobj_create("/dev/null".as_ref(), false))? {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
        other => return Err(case.breach("os.syncobj_create", format!("answered {other:?} for `/dev/null`, not `InvalidInput`"))),
    }
    let Some(node) = render_node(w) else { return Ok(()) };
    let obj = match case.served("os.syncobj_create", os.syncobj_create(&node, false))? {
        Err(e) if out_of_reach(&e) => return Ok(()),
        made => case.setup("os.syncobj_create", made)?,
    };
    let early = case.setup("os.syncobj_wait", os.syncobj_wait(&obj, 1))?;
    case.ensure(!early, "os.syncobj_wait", || "a new syncobj has signalled point 1".into())?;
    let signalled = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.setup("os.syncobj_eventfd", os.syncobj_eventfd(&obj, 2, &signalled))?;
    let by = case.setup("os.syncobj_wait_by", os.syncobj_wait_by(&obj, 1, case.after(Duration::from_millis(5))))?;
    case.ensure(by.is_none(), "os.syncobj_wait_by", || "a wait for an unsignalled point answered done".into())?;
    case.setup("os.syncobj_signal", os.syncobj_signal(&obj, 1))?;
    case.setup("os.syncobj_signal", os.syncobj_signal(&obj, 2))?;
    let last = case.setup("os.syncobj_query", os.syncobj_query(&obj))?;
    case.ensure(last == 2, "os.syncobj_query", || format!("reported {last} after points 1 and 2"))?;
    let told = case.setup("os.poll_by", os.poll_by(&mut [PollEntry::new(&signalled, Interest::READABLE)], case.after(Duration::from_secs(1))))?;
    case.ensure(told.is_some(), "os.syncobj_eventfd", || "the eventfd armed at point 2 is not readable after its signal".into())?;
    let two = case.setup("os.syncobj_wait", os.syncobj_wait(&obj, 2))?;
    case.ensure(two, "os.syncobj_wait", || "point 2 not signalled after its signal".into())?;
    match os.syncobj_signal(&obj, 2) {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
        other => return Err(case.breach("os.syncobj_signal", format!("answered {other:?} for point 2 again, not `InvalidInput`"))),
    }
    let file = case.setup("os.syncobj_export_sync_file", os.syncobj_export_sync_file(&obj, 2))?;
    let signalled = case.setup("os.poll", file.signalled(os))?;
    case.ensure(signalled, "os.syncobj_export_sync_file", || "point 2's sync file is not signalled".into())?;
    case.setup("os.syncobj_import_sync_file", os.syncobj_import_sync_file(&obj, &file, 3))?;
    let three = case.setup("os.syncobj_wait", os.syncobj_wait(&obj, 3))?;
    case.ensure(three, "os.syncobj_import_sync_file", || "point 3, set from a signalled file, has not signalled".into())?;
    let other = case.setup("os.syncobj_create", os.syncobj_create(&node, false))?;
    case.setup("os.syncobj_transfer", os.syncobj_transfer(&other, 1, &obj, 3))?;
    let moved = case.setup("os.syncobj_wait", os.syncobj_wait(&other, 1))?;
    case.ensure(moved, "os.syncobj_transfer", || "point 1 given a signalled point 3 has not signalled".into())?;
    let exported = case.setup("os.syncobj_export", os.syncobj_export(&obj))?;
    let again = case.setup("os.syncobj_import", os.syncobj_import(&node, exported.descriptor()))?;
    let seen = case.setup("os.syncobj_query", os.syncobj_query(&again))?;
    case.ensure(seen == 3, "os.syncobj_import", || format!("the imported syncobj reports {seen}, not 3"))
}

/// The machine's first render node, if its files list one.
fn render_node<W: World>(w: &W) -> Option<PathBuf> {
    let mut names: Vec<_> = w
        .fs()
        .read_dir("/dev/dri")
        .ok()?
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n.to_string_lossy().starts_with("renderD"))
        .collect();
    names.sort();
    names.into_iter().next().map(|n| PathBuf::from("/dev/dri").join(n))
}
