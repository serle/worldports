//! Every call of the system calls part on dma-bufs, sync files, DRM syncobjs and process
//! identities, each made once at a site. The fence calls are made on `/dev/null`, so the world
//! refuses them or the device answers `ENOTTY`: what is checked is that each is told, once, at the
//! program's line.

use std::{fs::File, os::fd::OwnedFd, path::Path};

use worldports::{DmaBuf, EventfdFlags, SyncAccess, SyncFile, Syncobj, World, conformance::Breach, os_calls, prelude::*};

use super::{Lines, told};

/// A descriptor of `/dev/null` in `w`'s `Os`.
fn null<W: World>(w: &W) -> <W::Os as Os>::Fd {
    w.os().adopt_fd(OwnedFd::from(File::open("/dev/null").expect("/dev/null"))).map_err(|e| e.error).expect("adopt_fd")
}

/// Makes each call once; its answer is the lines the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn sharing<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let buf = DmaBuf::from_exported(null(w), 4096);
    // SAFETY: `/dev/null` has no requests: every `ioctl` on it answers `ENOTTY`, so no driver
    // reads a sync file's request as its own.
    let file = unsafe { SyncFile::from_exported(null(w)) };
    // SAFETY: as above, for the DRM requests; the handle names nothing.
    let obj = unsafe { Syncobj::from_handle(null(w), 1) };
    let _ = told!(lines, w, os_calls::DmaBufSyncStart, dma_buf_sync_start(&buf, SyncAccess::Read));
    let _ = told!(lines, w, os_calls::DmaBufSyncEnd, dma_buf_sync_end(&buf, SyncAccess::Read));
    let _ = told!(lines, w, os_calls::DmaBufExportSyncFile, dma_buf_export_sync_file(&buf, SyncAccess::Write));
    let _ = told!(lines, w, os_calls::DmaBufImportSyncFile, dma_buf_import_sync_file(&buf, &file, SyncAccess::Write));
    let _ = told!(lines, w, os_calls::DmaBufInfo, dma_buf_info(&buf));
    let _ = told!(lines, w, os_calls::DescriptorKind, descriptor_kind(&buf));
    let _ = told!(lines, w, os_calls::SyncFileMerge, sync_file_merge(&file, &file, c"merged"));
    let _ = told!(lines, w, os_calls::SyncFileInfo, sync_file_info(&file));
    let _ = told!(lines, w, os_calls::SyncobjCreate, syncobj_create(Path::new("/dev/null"), false));
    let _ = told!(lines, w, os_calls::SyncobjImport, syncobj_import(Path::new("/dev/null"), &file));
    let _ = told!(lines, w, os_calls::SyncobjExport, syncobj_export(&obj));
    let _ = told!(lines, w, os_calls::SyncobjSignal, syncobj_signal(&obj, 0));
    let _ = told!(lines, w, os_calls::SyncobjQuery, syncobj_query(&obj));
    let _ = told!(lines, w, os_calls::SyncobjWait, syncobj_wait(&obj, 1));
    let now = w.clock().now();
    let _ = told!(lines, w, os_calls::SyncobjWaitBy, syncobj_wait_by(&obj, 1, now));
    let signalled = w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let _ = told!(lines, w, os_calls::SyncobjEventfd, syncobj_eventfd(&obj, 1, &signalled));
    let _ = told!(lines, w, os_calls::SyncobjTransfer, syncobj_transfer(&obj, 2, &obj, 1));
    let _ = told!(lines, w, os_calls::SyncobjExportSyncFile, syncobj_export_sync_file(&obj, 1));
    let _ = told!(lines, w, os_calls::SyncobjImportSyncFile, syncobj_import_sync_file(&obj, &file, 3));
    let _ = told!(lines, w, os_calls::SelfIdentity, self_identity());
    let _ = told!(lines, w, os_calls::MemoryPins, memory_pins());
    let _ = told!(lines, w, os_calls::PeerPidfd, peer_pidfd(&file));
    if let Ok(me) = w.os().pidfd_open(w.os().getpid()) {
        let _ = told!(lines, w, os_calls::ProcessIdentity, process_identity(&me));
    }
    Ok(lines.text())
}
