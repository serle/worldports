//! The fence `ioctl`s: a dma-buf's (`DMA_BUF_IOCTL_*`), a sync file's (`SYNC_IOC_*`) and a DRM
//! device's syncobj requests (`DRM_IOCTL_SYNCOBJ_*`). Each request's structure is the kernel's
//! (v7.0 uapi), its size checked at compile time against the request number's size field.

use core::ffi::CStr;
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    string::String,
    vec::Vec,
};

use super::check;

/// `DMA_BUF_IOCTL_SYNC`: `_IOW('b', 0, struct dma_buf_sync)`.
const DMA_BUF_IOCTL_SYNC: libc::Ioctl = 0x4008_6200;
/// `DMA_BUF_IOCTL_EXPORT_SYNC_FILE`: `_IOWR('b', 2, struct dma_buf_export_sync_file)`.
const DMA_BUF_IOCTL_EXPORT_SYNC_FILE: libc::Ioctl = 0xC008_6202;
/// `DMA_BUF_IOCTL_IMPORT_SYNC_FILE`: `_IOW('b', 3, struct dma_buf_import_sync_file)`.
const DMA_BUF_IOCTL_IMPORT_SYNC_FILE: libc::Ioctl = 0x4008_6203;
/// `DMA_BUF_SYNC_END`; `DMA_BUF_SYNC_START` is 0.
const DMA_BUF_SYNC_END: u64 = 4;
/// `SYNC_IOC_MERGE`: `_IOWR('>', 3, struct sync_merge_data)`.
const SYNC_IOC_MERGE: libc::Ioctl = 0xC030_3E03;
/// `SYNC_IOC_FILE_INFO`: `_IOWR('>', 4, struct sync_file_info)`.
const SYNC_IOC_FILE_INFO: libc::Ioctl = 0xC038_3E04;
/// `DRM_IOCTL_SYNCOBJ_CREATE`: `DRM_IOWR(0xBF, struct drm_syncobj_create)`.
const SYNCOBJ_CREATE: libc::Ioctl = 0xC008_64BF;
/// `DRM_IOCTL_SYNCOBJ_DESTROY`: `DRM_IOWR(0xC0, struct drm_syncobj_destroy)`.
const SYNCOBJ_DESTROY: libc::Ioctl = 0xC008_64C0;
/// `DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD`: `DRM_IOWR(0xC1, struct drm_syncobj_handle)`.
const SYNCOBJ_HANDLE_TO_FD: libc::Ioctl = 0xC018_64C1;
/// `DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE`: `DRM_IOWR(0xC2, struct drm_syncobj_handle)`.
const SYNCOBJ_FD_TO_HANDLE: libc::Ioctl = 0xC018_64C2;
/// `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`: `DRM_IOWR(0xCA, struct drm_syncobj_timeline_wait)`.
const SYNCOBJ_TIMELINE_WAIT: libc::Ioctl = 0xC030_64CA;
/// `DRM_IOCTL_SYNCOBJ_QUERY`: `DRM_IOWR(0xCB, struct drm_syncobj_timeline_array)`.
const SYNCOBJ_QUERY: libc::Ioctl = 0xC018_64CB;
/// `DRM_IOCTL_SYNCOBJ_TRANSFER`: `DRM_IOWR(0xCC, struct drm_syncobj_transfer)`.
const SYNCOBJ_TRANSFER: libc::Ioctl = 0xC020_64CC;
/// `DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL`: `DRM_IOWR(0xCD, struct drm_syncobj_timeline_array)`.
const SYNCOBJ_TIMELINE_SIGNAL: libc::Ioctl = 0xC018_64CD;
/// `DRM_IOCTL_SYNCOBJ_EVENTFD`: `DRM_IOWR(0xCF, struct drm_syncobj_eventfd)`.
const SYNCOBJ_EVENTFD: libc::Ioctl = 0xC018_64CF;
/// `DRM_SYNCOBJ_CREATE_SIGNALED`.
const CREATE_SIGNALED: u32 = 1;
/// `DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE` and `DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE`.
const SYNC_FILE: u32 = 1;
/// `DRM_SYNCOBJ_*_FLAGS_TIMELINE`: the handle-to-fd and fd-to-handle requests' point is read.
const TIMELINE: u32 = 2;
/// `DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT`.
const WAIT_FOR_SUBMIT: u32 = 2;
/// The `dmabuf` file system's magic number (`DMA_BUF_MAGIC`): every dma-buf's `f_type`.
pub(crate) const DMA_BUF_MAGIC: i64 = 0x444D_4142;
/// The major device number of DRM's device nodes (`DRM_MAJOR`).
pub(crate) const DRM_MAJOR: u32 = 226;

#[repr(C)]
struct DmaBufSync {
    flags: u64,
}
#[repr(C)]
struct DmaBufSyncFile {
    flags: u32,
    fd: i32,
}
#[repr(C)]
struct SyncMergeData {
    name: [u8; 32],
    fd2: i32,
    fence: i32,
    flags: u32,
    pad: u32,
}
#[repr(C)]
struct SyncFileInfoArg {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}
#[repr(C)]
struct SyncobjCreate {
    handle: u32,
    flags: u32,
}
#[repr(C)]
struct SyncobjHandle {
    handle: u32,
    flags: u32,
    fd: i32,
    pad: u32,
    point: u64,
}
#[repr(C)]
struct SyncobjTimelineWait {
    handles: u64,
    points: u64,
    timeout_nsec: i64,
    count_handles: u32,
    flags: u32,
    first_signaled: u32,
    pad: u32,
    deadline_nsec: u64,
}
#[repr(C)]
struct SyncobjTimelineArray {
    handles: u64,
    points: u64,
    count_handles: u32,
    flags: u32,
}
#[repr(C)]
struct SyncobjTransfer {
    src_handle: u32,
    dst_handle: u32,
    src_point: u64,
    dst_point: u64,
    flags: u32,
    pad: u32,
}
#[repr(C)]
struct SyncobjEventfd {
    handle: u32,
    flags: u32,
    point: u64,
    fd: i32,
    pad: u32,
}

const _: () = assert!(size_of::<DmaBufSync>() == 8, "`DMA_BUF_IOCTL_SYNC`'s size field");
const _: () = assert!(size_of::<DmaBufSyncFile>() == 8, "`DMA_BUF_IOCTL_*_SYNC_FILE`'s size field");
const _: () = assert!(size_of::<SyncMergeData>() == 48, "`SYNC_IOC_MERGE`'s size field");
const _: () = assert!(size_of::<SyncFileInfoArg>() == 56, "`SYNC_IOC_FILE_INFO`'s size field");
const _: () = assert!(size_of::<SyncobjCreate>() == 8, "`DRM_IOCTL_SYNCOBJ_CREATE`'s size field");
const _: () = assert!(size_of::<SyncobjHandle>() == 24, "`DRM_IOCTL_SYNCOBJ_*_TO_*`'s size field");
const _: () = assert!(size_of::<SyncobjTimelineWait>() == 48, "`DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`'s size field");
const _: () = assert!(size_of::<SyncobjTimelineArray>() == 24, "`DRM_IOCTL_SYNCOBJ_QUERY`'s size field");
const _: () = assert!(size_of::<SyncobjTransfer>() == 32, "`DRM_IOCTL_SYNCOBJ_TRANSFER`'s size field");
const _: () = assert!(size_of::<SyncobjEventfd>() == 24, "`DRM_IOCTL_SYNCOBJ_EVENTFD`'s size field");

/// Owns a descriptor a request just made.
///
/// # Safety
///
/// `fd` is a descriptor the request just installed in this process, owned by nobody else.
unsafe fn made(fd: i32) -> OwnedFd {
    // SAFETY: the caller's contract.
    unsafe { OwnedFd::from_raw_fd(fd) }
}

/// `DMA_BUF_IOCTL_SYNC` of `access` (the kernel's read and write bits), its start or its end.
///
/// # Safety
///
/// `buf` is a dma-buf: another driver may read the request as its own and write past the
/// argument.
pub(crate) unsafe fn dma_buf_sync(buf: BorrowedFd<'_>, access: u32, end: bool) -> io::Result<()> {
    let arg = DmaBufSync {
        flags: u64::from(access) | if end { DMA_BUF_SYNC_END } else { 0 },
    };
    // SAFETY: `buf` is a dma-buf (this fn's `# Safety`), whose `DMA_BUF_IOCTL_SYNC` reads `arg`.
    check(unsafe { libc::ioctl(buf.as_raw_fd(), DMA_BUF_IOCTL_SYNC, &raw const arg) }).map(drop)
}

/// `DMA_BUF_IOCTL_EXPORT_SYNC_FILE` of the fences `access` must wait for: a new sync file.
///
/// # Safety
///
/// As [`dma_buf_sync`].
pub(crate) unsafe fn dma_buf_export_sync_file(buf: BorrowedFd<'_>, access: u32) -> io::Result<OwnedFd> {
    let mut arg = DmaBufSyncFile { flags: access, fd: -1 };
    // SAFETY: `buf` is a dma-buf (this fn's `# Safety`), whose request reads and writes `arg`.
    check(unsafe { libc::ioctl(buf.as_raw_fd(), DMA_BUF_IOCTL_EXPORT_SYNC_FILE, &raw mut arg) })?;
    // SAFETY: a successful export installed `arg.fd`, close-on-exec, for this call alone.
    Ok(unsafe { made(arg.fd) })
}

/// `DMA_BUF_IOCTL_IMPORT_SYNC_FILE` of `file`'s fences as `access` work on `buf`.
///
/// # Safety
///
/// As [`dma_buf_sync`].
pub(crate) unsafe fn dma_buf_import_sync_file(buf: BorrowedFd<'_>, file: BorrowedFd<'_>, access: u32) -> io::Result<()> {
    let arg = DmaBufSyncFile { flags: access, fd: file.as_raw_fd() };
    // SAFETY: `buf` is a dma-buf (this fn's `# Safety`), whose request reads `arg`; `file` is
    // open for the call, and the kernel refuses one that is no sync file.
    check(unsafe { libc::ioctl(buf.as_raw_fd(), DMA_BUF_IOCTL_IMPORT_SYNC_FILE, &raw const arg) }).map(drop)
}

/// The first 31 bytes of `name`, NUL-padded: a sync file's name field.
fn name_field(name: &CStr) -> [u8; 32] {
    let mut out = [0; 32];
    let bytes = name.to_bytes();
    let len = bytes.len().min(31);
    out[..len].copy_from_slice(&bytes[..len]);
    out
}

/// `SYNC_IOC_MERGE` of `a` and `b`, named `name`: a new sync file.
///
/// # Safety
///
/// `a` is a sync file: another driver may read the request as its own.
pub(crate) unsafe fn sync_file_merge(a: BorrowedFd<'_>, b: BorrowedFd<'_>, name: &CStr) -> io::Result<OwnedFd> {
    let mut arg = SyncMergeData {
        name: name_field(name),
        fd2: b.as_raw_fd(),
        fence: -1,
        flags: 0,
        pad: 0,
    };
    // SAFETY: `a` is a sync file (this fn's `# Safety`), whose `SYNC_IOC_MERGE` reads and writes
    // `arg`; `b` is open for the call, and the kernel refuses one that is no sync file.
    check(unsafe { libc::ioctl(a.as_raw_fd(), SYNC_IOC_MERGE, &raw mut arg) })?;
    // SAFETY: a successful merge installed `arg.fence`, close-on-exec, for this call alone.
    Ok(unsafe { made(arg.fence) })
}

/// `SYNC_IOC_FILE_INFO` of `file`, with no per-fence array: its name, status and fence count.
///
/// # Safety
///
/// `file` is a sync file: another driver may read the request as its own.
pub(crate) unsafe fn sync_file_info(file: BorrowedFd<'_>) -> io::Result<(String, i32, u32)> {
    let mut arg = SyncFileInfoArg {
        name: [0; 32],
        status: 0,
        flags: 0,
        num_fences: 0,
        pad: 0,
        sync_fence_info: 0,
    };
    // SAFETY: `file` is a sync file (this fn's `# Safety`), whose `SYNC_IOC_FILE_INFO` writes
    // `arg`; a zero `num_fences` asks for no per-fence array, so `sync_fence_info` is not read.
    check(unsafe { libc::ioctl(file.as_raw_fd(), SYNC_IOC_FILE_INFO, &raw mut arg) })?;
    let bytes: Vec<u8> = arg.name.iter().copied().take_while(|b| *b != 0).collect();
    Ok((String::from_utf8_lossy(&bytes).into_owned(), arg.status, arg.num_fences))
}

/// `DRM_IOCTL_SYNCOBJ_CREATE` on `dev`, signalled when `signalled`: the new handle.
///
/// # Safety
///
/// `dev` is a DRM device file: another driver may read the request as its own.
pub(crate) unsafe fn syncobj_create(dev: BorrowedFd<'_>, signalled: bool) -> io::Result<u32> {
    let mut arg = SyncobjCreate {
        handle: 0,
        flags: if signalled { CREATE_SIGNALED } else { 0 },
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`), whose request reads and writes `arg`.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_CREATE, &raw mut arg) })?;
    Ok(arg.handle)
}

/// `DRM_IOCTL_SYNCOBJ_DESTROY` of `handle` on `dev`.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_destroy(dev: BorrowedFd<'_>, handle: u32) -> io::Result<()> {
    let mut arg = SyncobjCreate { handle, flags: 0 };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`), whose request reads `arg`.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_DESTROY, &raw mut arg) }).map(drop)
}

/// `DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD` of `handle` on `dev`: the syncobj's own descriptor, or, with
/// `sync_file`, a sync file of its fence at `point`. Close-on-exec.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_handle_to_fd(dev: BorrowedFd<'_>, handle: u32, sync_file: bool, point: u64) -> io::Result<OwnedFd> {
    let flags = if sync_file { SYNC_FILE | if point == 0 { 0 } else { TIMELINE } } else { 0 };
    let mut arg = SyncobjHandle { handle, flags, fd: -1, pad: 0, point };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`), whose request reads and writes `arg`.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_HANDLE_TO_FD, &raw mut arg) })?;
    // SAFETY: a successful request installed `arg.fd`, close-on-exec, for this call alone.
    Ok(unsafe { made(arg.fd) })
}

/// `DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE` on `dev`: `fd`, a syncobj's descriptor, as a new handle
/// (`into` `None`), or `fd`, a sync file, set as `into`'s fence at `point`.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_fd_to_handle(dev: BorrowedFd<'_>, fd: BorrowedFd<'_>, into: Option<u32>, point: u64) -> io::Result<u32> {
    let flags = if into.is_some() { SYNC_FILE | if point == 0 { 0 } else { TIMELINE } } else { 0 };
    let mut arg = SyncobjHandle {
        handle: into.unwrap_or(0),
        flags,
        fd: fd.as_raw_fd(),
        pad: 0,
        point,
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`), whose request reads and writes `arg`;
    // `fd` is open for the call, and the kernel refuses a descriptor of the wrong kind.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_FD_TO_HANDLE, &raw mut arg) })?;
    Ok(arg.handle)
}

/// `DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL` of `handle` at `point`.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_timeline_signal(dev: BorrowedFd<'_>, handle: u32, point: u64) -> io::Result<()> {
    let arg = SyncobjTimelineArray {
        handles: (&raw const handle).addr() as u64,
        points: (&raw const point).addr() as u64,
        count_handles: 1,
        flags: 0,
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`); the request reads `arg` and the one
    // handle and point it names, both live for the call.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_TIMELINE_SIGNAL, &raw const arg) }).map(drop)
}

/// `DRM_IOCTL_SYNCOBJ_QUERY` of `handle`: its last signalled point.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_query(dev: BorrowedFd<'_>, handle: u32) -> io::Result<u64> {
    let mut point = 0_u64;
    let arg = SyncobjTimelineArray {
        handles: (&raw const handle).addr() as u64,
        points: (&raw mut point).addr() as u64,
        count_handles: 1,
        flags: 0,
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`); the request reads the handle and
    // writes one point, both live for the call.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_QUERY, &raw const arg) })?;
    Ok(point)
}

/// `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT` for `handle` at `point` until the absolute
/// `CLOCK_MONOTONIC` time `until_nsec`, waiting for the point's submission too.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_timeline_wait(dev: BorrowedFd<'_>, handle: u32, point: u64, until_nsec: i64) -> io::Result<()> {
    let mut arg = SyncobjTimelineWait {
        handles: (&raw const handle).addr() as u64,
        points: (&raw const point).addr() as u64,
        timeout_nsec: until_nsec,
        count_handles: 1,
        flags: WAIT_FOR_SUBMIT,
        first_signaled: 0,
        pad: 0,
        deadline_nsec: 0,
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`); the request reads the handle and the
    // point, both live for the call, and writes `arg`.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_TIMELINE_WAIT, &raw mut arg) }).map(drop)
}

/// `DRM_IOCTL_SYNCOBJ_TRANSFER` of `src`'s `src_point` to `dst`'s `dst_point`, both handles of
/// `dev`.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_transfer(dev: BorrowedFd<'_>, dst: u32, dst_point: u64, src: u32, src_point: u64) -> io::Result<()> {
    let mut arg = SyncobjTransfer {
        src_handle: src,
        dst_handle: dst,
        src_point,
        dst_point,
        flags: 0,
        pad: 0,
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`), whose request reads `arg`.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_TRANSFER, &raw mut arg) }).map(drop)
}

/// `DRM_IOCTL_SYNCOBJ_EVENTFD`: adds one to `eventfd` once `handle` has signalled `point`.
///
/// # Safety
///
/// As [`syncobj_create`].
pub(crate) unsafe fn syncobj_eventfd(dev: BorrowedFd<'_>, handle: u32, point: u64, eventfd: BorrowedFd<'_>) -> io::Result<()> {
    let arg = SyncobjEventfd {
        handle,
        flags: 0,
        point,
        fd: eventfd.as_raw_fd(),
        pad: 0,
    };
    // SAFETY: `dev` is a DRM device (this fn's `# Safety`), whose request reads `arg` and takes its
    // own reference to the eventfd.
    check(unsafe { libc::ioctl(dev.as_raw_fd(), SYNCOBJ_EVENTFD, &raw const arg) }).map(drop)
}

#[cfg(test)]
mod tests {
    use super::name_field;

    #[test]
    fn a_name_is_cut_to_31_bytes_and_ends_in_nul() {
        let long = c"spx-quotes-fence-with-a-very-long-name-indeed";
        let field = name_field(long);
        assert_eq!(field[31], 0);
        assert_eq!(field[0], b's');
        assert_eq!(name_field(c"")[0], 0);
    }
}
