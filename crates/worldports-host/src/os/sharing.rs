//! `LibcOs`'s calls for sharing between devices and processes: a dma-buf's requests, a sync
//! file's, DRM syncobjs (each in a render-node file of its own), and the identity of a process
//! across a socket.
//!
//! A dma-buf is checked before every request on it (its file is on the `dmabuf` file system, one
//! `fstatfs`), because `DmaBuf::from_exported` names any descriptor one and another driver would
//! read the request as its own. A DRM node is checked once, at the open (a character device of
//! DRM's major number). A sync file is the world's own make, or one its caller adopted with
//! `SyncFile::from_exported`'s promise.

use core::ffi::c_int;
use std::{
    format, io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    string::String,
};

use super::{LibcOs, process::read_proc};
use crate::{Fcntl, Kernel, LibcFd, LibcPidfd, linux::os as raw};
use worldports::{Clock, DescriptorKind, DmaBuf, DmaBufInfo, Pins, ProcessIdentity, RlimitResource, Seals, Statx, StatxMask, SyncFile, Syncobj, Timestamp};

/// Why a descriptor named a dma-buf was refused.
const NOT_A_DMA_BUF: &str = "the descriptor is not a dma-buf";
/// Why a node was refused for a syncobj.
const NOT_A_DRM_NODE: &str = "the node is not a DRM device";

/// The `VmPin` and `VmLck` lines of a `/proc/<pid>/status` report, in bytes.
fn pins_of(status: &str) -> io::Result<(u64, u64)> {
    let kib = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|rest| rest.trim().strip_suffix("kB"))
            .and_then(|n| n.trim().parse::<u64>().ok())
            .map(|n| n.saturating_mul(1024))
    };
    match (kib("VmPin:"), kib("VmLck:")) {
        (Some(pinned), Some(locked)) => Ok((pinned, locked)),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "the status report lacks `VmPin` or `VmLck`")),
    }
}

/// Whether `st` is a DRM device node: a character device of DRM's major number.
fn is_drm_node(st: &Statx) -> bool {
    u32::from(st.mode) & libc::S_IFMT == libc::S_IFCHR && st.rdev.0 == raw::DRM_MAJOR
}

/// The dma-buf lines of an `fdinfo` report.
fn dma_buf_info_of(text: &str) -> io::Result<DmaBufInfo> {
    let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key).map(str::trim));
    let number = |key: &str| field(key).and_then(|v| v.parse::<u64>().ok());
    let missing = || io::Error::new(io::ErrorKind::InvalidData, "the fdinfo report has no dma-buf lines");
    let size = number("size:").ok_or_else(missing)?;
    let exporter = field("exp_name:").ok_or_else(missing)?;
    let name = field("name:").filter(|n| !n.is_empty()).map(String::from);
    Ok(DmaBufInfo::new(size, String::from(exporter), name, number("ino:").unwrap_or(0), number("count:").unwrap_or(0)))
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// `buf`'s descriptor, checked to be a dma-buf.
    pub(super) fn dma_buf_fd<'a, L>(&self, buf: &'a DmaBuf<LibcFd<K>, L>) -> io::Result<BorrowedFd<'a>> {
        let fd = buf.descriptor().as_fd();
        if self.kernel.fstatfs(fd)?.fs_type == raw::DMA_BUF_MAGIC.cast_unsigned() {
            Ok(fd)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, NOT_A_DMA_BUF))
        }
    }

    /// `memory_pins`: `VmPin` and `VmLck` of `/proc/self/status`, and `RLIMIT_MEMLOCK`.
    pub(super) fn pins_read(&self) -> io::Result<Pins> {
        let bytes = read_proc(&self.kernel, Path::new("/proc/self/status"))?;
        let (pinned, locked) = pins_of(&String::from_utf8_lossy(&bytes))?;
        let limit = self.kernel.getrlimit(RlimitResource::Memlock)?;
        Ok(Pins { pinned, locked, limit })
    }

    /// `buf`'s `fdinfo` report.
    pub(super) fn dma_buf_report<L>(&self, buf: &DmaBuf<LibcFd<K>, L>) -> io::Result<DmaBufInfo> {
        let fd = self.dma_buf_fd(buf)?;
        let bytes = read_proc(&self.kernel, Path::new(&format!("/proc/thread-self/fdinfo/{}", fd.as_raw_fd())))?;
        dma_buf_info_of(&String::from_utf8_lossy(&bytes))
    }

    /// What `fd` is: the filesystem says dma-buf, the kernel's name for the file says sync file,
    /// both say memfd (a shmem or hugetlbfs file named `/memfd:`), and the file's type says
    /// device node. The name is read from the calling thread's own table, which a thread that
    /// unshared its descriptors does not share with the process.
    pub(super) fn kind_of(&self, fd: BorrowedFd<'_>) -> io::Result<DescriptorKind> {
        let fs = self.kernel.fstatfs(fd)?.fs_type;
        if fs == raw::DMA_BUF_MAGIC.cast_unsigned() {
            return Ok(DescriptorKind::DmaBuf);
        }
        let path = self.kernel.readlinkat(None, Path::new(&format!("/proc/thread-self/fd/{}", fd.as_raw_fd())))?;
        let name = path.as_os_str().as_bytes();
        if name == b"anon_inode:sync_file" {
            return Ok(DescriptorKind::SyncFile);
        }
        let memory_fs = fs == libc::TMPFS_MAGIC.cast_unsigned() || fs == libc::HUGETLBFS_MAGIC.cast_unsigned();
        if memory_fs && name.starts_with(b"/memfd:") {
            return Ok(DescriptorKind::Memfd {
                seals: Seals::from_bits_retain(self.kernel.fcntl(fd, Fcntl::GetSeals)?),
            });
        }
        let stat = self.kernel.statx(fd, StatxMask::BASIC_STATS)?;
        let format = u32::from(stat.mode) & libc::S_IFMT;
        if format == libc::S_IFCHR || format == libc::S_IFBLK {
            return Ok(DescriptorKind::Device {
                path,
                rdev: stat.rdev,
                block: format == libc::S_IFBLK,
            });
        }
        Ok(DescriptorKind::Other { path })
    }

    /// A syncobj made by `make` in a new file of `node`, refused unless `node` is a DRM device.
    pub(super) fn syncobj_in(&self, node: &Path, make: impl FnOnce(BorrowedFd<'_>) -> io::Result<u32>) -> io::Result<Syncobj<LibcFd<K>>> {
        let file = self.fd(self.kernel.openat(None, node, libc::O_RDWR | libc::O_CLOEXEC, 0)?);
        if !is_drm_node(&self.kernel.statx(file.as_fd(), StatxMask::BASIC_STATS)?) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, NOT_A_DRM_NODE));
        }
        let handle = make(file.as_fd())?;
        // SAFETY: `file` is a DRM device (checked above) that holds `handle`, made on it just
        // now; the value owns both, and closing the file frees the handle.
        Ok(unsafe { Syncobj::from_handle(file, handle) })
    }

    /// Makes `dst`'s `dst_point` signal with `src`'s `src_point`, `src` taken into `dst`'s file
    /// for the request and given up after.
    pub(super) fn syncobj_moved(&self, dst: &Syncobj<LibcFd<K>>, dst_point: u64, src: &Syncobj<LibcFd<K>>, src_point: u64) -> io::Result<()> {
        let into = dst.file().as_fd();
        // SAFETY: `src`'s file is a DRM device holding its handle (`Syncobj`'s promise).
        let src_fd = self.fd(unsafe { self.kernel.syncobj_handle_to_fd(src.file().as_fd(), src.handle(), false, 0)? });
        // SAFETY: `dst`'s file is a DRM device (`Syncobj`'s promise); `src_fd` is a syncobj's.
        let local = unsafe { self.kernel.syncobj_fd_to_handle(into, src_fd.as_fd(), None, 0)? };
        // SAFETY: as above; both handles are `into`'s.
        let moved = unsafe { self.kernel.syncobj_transfer(into, dst.handle(), dst_point, local, src_point) };
        // SAFETY: as above; `local` is this call's own handle, given up once.
        let _ = unsafe { self.kernel.syncobj_destroy(into, local) };
        moved
    }

    /// A pidfd of the process at the other end of `socket` (`SO_PEERPIDFD`).
    pub(super) fn peer_of(&self, socket: BorrowedFd<'_>) -> io::Result<LibcPidfd<K>> {
        let mut number = [0_u8; size_of::<c_int>()];
        let n = self.kernel.getsockopt(socket, libc::SOL_SOCKET, SO_PEERPIDFD, &mut number)?;
        let raw = c_int::from_ne_bytes(number);
        // The kernel answers the whole number with every descriptor; a short answer names bytes
        // it did not write, which must not be closed as a descriptor, so it is refused unowned.
        if n != number.len() || raw < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "SO_PEERPIDFD answered no descriptor"));
        }
        // SAFETY: the kernel installed `raw` in this process for this call (`SO_PEERPIDFD`
        // answers a new pidfd), and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        Ok(LibcPidfd::new(fd, self.kernel.clone()))
    }

    /// The identity of the process `pidfd` names: its pidfs inode.
    pub(super) fn identity_of(&self, pidfd: BorrowedFd<'_>) -> io::Result<ProcessIdentity> {
        Ok(ProcessIdentity::new(self.kernel.statx(pidfd, StatxMask::BASIC_STATS)?.ino))
    }

    /// Waits for `obj`'s `point` until `deadline` on this part's clock: `Some` once signalled.
    pub(super) fn syncobj_until(&self, obj: &Syncobj<LibcFd<K>>, point: u64, deadline: Option<Timestamp>) -> io::Result<Option<()>> {
        loop {
            let until = deadline.map_or(0, |d| {
                let ts = raw::monotonic_after(self.left(d));
                ts.tv_sec.saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec)
            });
            // SAFETY: `obj`'s file is a DRM device holding its handle (`Syncobj`'s promise).
            match unsafe { self.kernel.syncobj_timeline_wait(obj.file().as_fd(), obj.handle(), point, until) } {
                Ok(()) => return Ok(Some(())),
                Err(e) if e.raw_os_error() == Some(libc::ETIME) => match deadline {
                    Some(d) if !self.passed(d) => {}
                    _ => return Ok(None),
                },
                Err(e) => return Err(e),
            }
        }
    }
}

/// `SO_PEERPIDFD`, which the `libc` crate does not name.
const SO_PEERPIDFD: c_int = 77;

/// A sync file the world just made from `fd`.
pub(super) fn made_sync_file<K: Kernel>(fd: LibcFd<K>) -> SyncFile<LibcFd<K>> {
    // SAFETY: every caller passes the descriptor a sync-file-making request just answered.
    unsafe { SyncFile::from_exported(fd) }
}

/// Expands to `LibcOs`'s calls on dma-bufs, sync files and syncobjs, as items of its `Os`
/// implementation.
macro_rules! sharing_impl {
    () => {
        #[track_caller]
        fn peer_pidfd(&self, socket: &impl AsDescriptor<Self>) -> io::Result<LibcPidfd<K>> {
            typed!(self, PeerPidfd, ("{}", socket.as_descriptor()), {
                let fd = socket.as_descriptor().fd()?;
                self.peer_of(fd)
            })
        }
        #[track_caller]
        fn process_identity(&self, pidfd: &LibcPidfd<K>) -> io::Result<ProcessIdentity> {
            typed!(self, ProcessIdentity, ("{pidfd:?}"), self.identity_of(pidfd.as_fd()))
        }
        #[track_caller]
        fn self_identity(&self) -> io::Result<ProcessIdentity> {
            typed!(self, SelfIdentity, (""), {
                let me = self.fd(self.kernel.pidfd_open(self.kernel.getpid())?);
                self.identity_of(me.as_fd())
            })
        }
        #[inline]
        #[track_caller]
        fn memory_pins(&self) -> io::Result<Pins> {
            typed!(self, MemoryPins, (""), self.pins_read())
        }
        #[inline]
        #[track_caller]
        fn dma_buf_sync_start<L>(&self, buf: &DmaBuf<LibcFd<K>, L>, access: SyncAccess) -> io::Result<()> {
            typed!(self, DmaBufSyncStart, ("{buf:?} {access:?}"), {
                let fd = self.dma_buf_fd(buf)?;
                // SAFETY: `fd` is a dma-buf, checked on the line above.
                unsafe { self.kernel.dma_buf_sync(fd, access.bits(), false) }
            })
        }
        #[inline]
        #[track_caller]
        fn dma_buf_sync_end<L>(&self, buf: &DmaBuf<LibcFd<K>, L>, access: SyncAccess) -> io::Result<()> {
            typed!(self, DmaBufSyncEnd, ("{buf:?} {access:?}"), {
                let fd = self.dma_buf_fd(buf)?;
                // SAFETY: `fd` is a dma-buf, checked on the line above.
                unsafe { self.kernel.dma_buf_sync(fd, access.bits(), true) }
            })
        }
        #[track_caller]
        fn dma_buf_export_sync_file<L>(&self, buf: &DmaBuf<LibcFd<K>, L>, access: SyncAccess) -> io::Result<SyncFile<LibcFd<K>>> {
            typed!(self, DmaBufExportSyncFile, ("{buf:?} {access:?}"), {
                let fd = self.dma_buf_fd(buf)?;
                // SAFETY: `fd` is a dma-buf, checked on the line above.
                let file = unsafe { self.kernel.dma_buf_export_sync_file(fd, access.bits())? };
                Ok(sharing::made_sync_file(self.fd(file)))
            })
        }
        #[track_caller]
        fn dma_buf_import_sync_file<L>(&self, buf: &DmaBuf<LibcFd<K>, L>, file: &SyncFile<LibcFd<K>>, access: SyncAccess) -> io::Result<()> {
            typed!(self, DmaBufImportSyncFile, ("{buf:?} {file:?} {access:?}"), {
                let fd = self.dma_buf_fd(buf)?;
                // SAFETY: `fd` is a dma-buf, checked on the line above.
                unsafe { self.kernel.dma_buf_import_sync_file(fd, file.descriptor().as_fd(), access.bits()) }
            })
        }
        #[track_caller]
        fn dma_buf_info<L>(&self, buf: &DmaBuf<LibcFd<K>, L>) -> io::Result<DmaBufInfo> {
            typed!(self, DmaBufInfo, ("{buf:?}"), self.dma_buf_report(buf))
        }
        #[track_caller]
        fn descriptor_kind(&self, fd: &impl AsDescriptor<Self>) -> io::Result<DescriptorKind> {
            typed!(self, DescriptorKind, ("{}", fd.as_descriptor()), self.kind_of(fd.as_descriptor().fd()?))
        }
        #[track_caller]
        fn sync_file_merge(&self, a: &SyncFile<LibcFd<K>>, b: &SyncFile<LibcFd<K>>, name: &CStr) -> io::Result<SyncFile<LibcFd<K>>> {
            typed!(self, SyncFileMerge, ("{a:?} {b:?} {name:?}"), {
                // SAFETY: `a` is a sync file (`SyncFile`'s promise).
                let merged = unsafe { self.kernel.sync_file_merge(a.descriptor().as_fd(), b.descriptor().as_fd(), name)? };
                Ok(sharing::made_sync_file(self.fd(merged)))
            })
        }
        #[track_caller]
        fn sync_file_info(&self, file: &SyncFile<LibcFd<K>>) -> io::Result<SyncFileInfo> {
            typed!(self, SyncFileInfo, ("{file:?}"), {
                // SAFETY: `file` is a sync file (`SyncFile`'s promise).
                let (name, status, fences) = unsafe { self.kernel.sync_file_info(file.descriptor().as_fd())? };
                Ok(SyncFileInfo::new(name, status, fences))
            })
        }
        #[track_caller]
        fn syncobj_create(&self, node: &Path, signalled: bool) -> io::Result<Syncobj<LibcFd<K>>> {
            typed!(self, SyncobjCreate, ("{} signalled {signalled}", node.display()), {
                // SAFETY: `syncobj_in` hands over a DRM device it checked.
                self.syncobj_in(node, |dev| unsafe { self.kernel.syncobj_create(dev, signalled) })
            })
        }
        #[track_caller]
        fn syncobj_import(&self, node: &Path, fd: &impl AsDescriptor<Self>) -> io::Result<Syncobj<LibcFd<K>>> {
            typed!(self, SyncobjImport, ("{} {}", node.display(), fd.as_descriptor()), {
                let from = fd.as_descriptor().fd()?;
                // SAFETY: `syncobj_in` hands over a DRM device it checked; the kernel refuses a
                // descriptor that is no syncobj.
                self.syncobj_in(node, |dev| unsafe { self.kernel.syncobj_fd_to_handle(dev, from, None, 0) })
            })
        }
        #[track_caller]
        fn syncobj_export(&self, obj: &Syncobj<LibcFd<K>>) -> io::Result<OpaqueFd<LibcFd<K>>> {
            typed!(self, SyncobjExport, ("{obj:?}"), {
                // SAFETY: `obj`'s file is a DRM device holding its handle (`Syncobj`'s promise).
                let fd = unsafe { self.kernel.syncobj_handle_to_fd(obj.file().as_fd(), obj.handle(), false, 0)? };
                Ok(OpaqueFd::new(self.fd(fd)))
            })
        }
        #[track_caller]
        fn syncobj_signal(&self, obj: &Syncobj<LibcFd<K>>, point: u64) -> io::Result<()> {
            typed!(self, SyncobjSignal, ("{obj:?} at {point}"), {
                let dev = obj.file().as_fd();
                if point != 0 {
                    // SAFETY: `obj`'s file is a DRM device holding its handle (`Syncobj`'s promise).
                    let last = unsafe { self.kernel.syncobj_query(dev, obj.handle())? };
                    if point <= last {
                        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a timeline point at or below the last signalled"));
                    }
                }
                // SAFETY: as above.
                unsafe { self.kernel.syncobj_timeline_signal(dev, obj.handle(), point) }
            })
        }
        #[track_caller]
        fn syncobj_query(&self, obj: &Syncobj<LibcFd<K>>) -> io::Result<u64> {
            // SAFETY: `obj`'s file is a DRM device holding its handle (`Syncobj`'s promise).
            typed!(self, SyncobjQuery, ("{obj:?}"), unsafe { self.kernel.syncobj_query(obj.file().as_fd(), obj.handle()) })
        }
        #[track_caller]
        fn syncobj_wait(&self, obj: &Syncobj<LibcFd<K>>, point: u64) -> io::Result<bool> {
            typed!(self, SyncobjWait, ("{obj:?} at {point}"), self.syncobj_until(obj, point, None).map(|done| done.is_some()))
        }
        #[track_caller]
        fn syncobj_wait_by(&self, obj: &Syncobj<LibcFd<K>>, point: u64, deadline: Timestamp) -> io::Result<Option<()>> {
            typed!(self, SyncobjWaitBy, ("{obj:?} at {point} by {deadline}"), self.syncobj_until(obj, point, Some(deadline)))
        }
        #[track_caller]
        fn syncobj_eventfd(&self, obj: &Syncobj<LibcFd<K>>, point: u64, eventfd: &impl AsDescriptor<Self>) -> io::Result<()> {
            let eventfd = eventfd.as_descriptor();
            typed!(self, SyncobjEventfd, ("{obj:?} at {point} to {eventfd}"), {
                let eventfd = eventfd.fd()?;
                // SAFETY: a `Syncobj`'s file is the DRM device that made its handle.
                unsafe { self.kernel.syncobj_eventfd(obj.file().as_fd(), obj.handle(), point, eventfd) }
            })
        }
        #[track_caller]
        fn syncobj_transfer(&self, dst: &Syncobj<LibcFd<K>>, dst_point: u64, src: &Syncobj<LibcFd<K>>, src_point: u64) -> io::Result<()> {
            typed!(
                self,
                SyncobjTransfer,
                ("{dst:?} at {dst_point} from {src:?} at {src_point}"),
                self.syncobj_moved(dst, dst_point, src, src_point)
            )
        }
        #[track_caller]
        fn syncobj_export_sync_file(&self, obj: &Syncobj<LibcFd<K>>, point: u64) -> io::Result<SyncFile<LibcFd<K>>> {
            typed!(self, SyncobjExportSyncFile, ("{obj:?} at {point}"), {
                // SAFETY: `obj`'s file is a DRM device holding its handle (`Syncobj`'s promise).
                let fd = unsafe { self.kernel.syncobj_handle_to_fd(obj.file().as_fd(), obj.handle(), true, point)? };
                Ok(sharing::made_sync_file(self.fd(fd)))
            })
        }
        #[track_caller]
        fn syncobj_import_sync_file(&self, obj: &Syncobj<LibcFd<K>>, file: &SyncFile<LibcFd<K>>, point: u64) -> io::Result<()> {
            typed!(self, SyncobjImportSyncFile, ("{obj:?} at {point} from {file:?}"), {
                // A timeline point may not hold a fence chain (a sync file exported from another
                // timeline point holds one): the kernel links it and warns. A merge of the file
                // with itself flattens it into the fences the chain holds.
                let flat = if point == 0 {
                    None
                } else {
                    let file = file.descriptor().as_fd();
                    // SAFETY: `file` is a sync file (`SyncFile`'s promise).
                    Some(self.fd(unsafe { self.kernel.sync_file_merge(file, file, c"flattened")? }))
                };
                let from = flat.as_ref().map_or_else(|| file.descriptor().as_fd(), AsFd::as_fd);
                // SAFETY: `obj`'s file is a DRM device holding its handle (`Syncobj`'s promise);
                // the kernel refuses a descriptor that is no sync file.
                unsafe { self.kernel.syncobj_fd_to_handle(obj.file().as_fd(), from, Some(obj.handle()), point) }.map(drop)
            })
        }
    };
}

pub(super) use sharing_impl;

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::{dma_buf_info_of, pins_of};

    #[test]
    fn a_udmabuf_report_reads_its_lines() {
        let text = "pos:\t0\nflags:\t02000002\nmnt_id:\t17\nino:\t4242\nsize:\t16384\ncount:\t2\nexp_name:\tudmabuf\nname:\t\n";
        let info = dma_buf_info_of(text).expect("a dma-buf report");
        assert_eq!((info.size, info.exporter.as_str(), info.name, info.inode, info.count), (16384, "udmabuf", None, 4242, 2));
    }

    #[test]
    fn a_report_without_the_lines_is_invalid_data() {
        let e = dma_buf_info_of("pos:\t0\nflags:\t02\n").expect_err("no dma-buf lines");
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn a_status_report_reads_its_pins_in_bytes() {
        let text = "Name:\tspx\nVmLck:\t       8 kB\nVmPin:\t    2048 kB\nVmHWM:\t 1 kB\n";
        assert_eq!(pins_of(text).ok(), Some((2048 * 1024, 8 * 1024)));
        assert_eq!(pins_of("Name:\tspx\nVmLck:\t8 kB\n").map_err(|e| e.kind()), Err(ErrorKind::InvalidData));
    }
}
