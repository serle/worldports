//! The fence objects devices share, on the real kernel: a udmabuf's fences and CPU bracket, sync
//! files, and a DRM syncobj's timeline on this machine's render node. A test whose device the
//! user cannot open says so and checks nothing more.

use std::{
    fs::{self, File},
    io::ErrorKind,
    os::fd::OwnedFd,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use crate::os_vfio;
use worldports::{CpuAccess, DmaBuf, EventfdFlags, MapFlags, Mapping, MemfdFlags, Prot, Seals, SyncAccess, SyncFile, Syncobj, VfioDmaFlags, World, conformance, prelude::*};
use worldports_host::{Host, Kernel, SystemClock};

const PAGE: usize = 4096;
const NODE: &str = "/dev/dri/renderD128";

/// Makes every fence call at least once: the two conformance cases, then each call on
/// `/dev/null`, which the world refuses or the device answers `ENOTTY`, so a machine without the
/// devices still announces every call.
pub(crate) fn sharing<K: Kernel + Default>(w: &Host<SystemClock, K>) {
    let _ = conformance::dma_buf_fences(w);
    let _ = conformance::syncobj_timeline(w);
    let _ = conformance::memory_pins_count_locks(w);
    let os = w.os();
    let null = || os.adopt_fd(OwnedFd::from(File::open("/dev/null").expect("/dev/null"))).map_err(|e| e.error).expect("adopt_fd");
    let buf = DmaBuf::from_exported(null(), PAGE);
    // SAFETY: `/dev/null` has no requests: every `ioctl` on it answers `ENOTTY`.
    let file = unsafe { SyncFile::from_exported(null()) };
    // SAFETY: as above.
    let obj = unsafe { Syncobj::from_handle(null(), 1) };
    let _ = os.dma_buf_sync_start(&buf, SyncAccess::Read);
    let _ = os.dma_buf_sync_end(&buf, SyncAccess::Read);
    let _ = os.dma_buf_export_sync_file(&buf, SyncAccess::Read);
    let _ = os.dma_buf_import_sync_file(&buf, &file, SyncAccess::Read);
    let _ = os.dma_buf_info(&buf);
    let _ = os.descriptor_kind(&buf);
    if let Ok(memfd) = os.memfd_create(c"kind", MemfdFlags::CLOEXEC) {
        let _ = os.descriptor_kind(&memfd);
    }
    let _ = os.sync_file_merge(&file, &file, c"null");
    let _ = os.sync_file_info(&file);
    let _ = os.syncobj_create(Path::new("/dev/null"), false);
    let _ = os.syncobj_import(Path::new("/dev/null"), &file);
    let _ = os.syncobj_export(&obj);
    let _ = os.syncobj_signal(&obj, 0);
    let _ = os.syncobj_query(&obj);
    let _ = os.syncobj_wait(&obj, 1);
    let _ = os.syncobj_wait_by(&obj, 1, w.clock().now());
    let eventfd = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let _ = os.syncobj_eventfd(&obj, 1, &eventfd);
    let _ = os.syncobj_transfer(&obj, 2, &obj, 1);
    let _ = os.syncobj_export_sync_file(&obj, 1);
    let _ = os.syncobj_import_sync_file(&obj, &file, 3);
    let _ = conformance::fds_with_bytes(w);
    let _ = conformance::peer_identity(w);
    let _ = os.peer_pidfd(&file);
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_fence_cases_pass_on_the_host() {
    conformance::dma_buf_fences(&Host).expect("dma_buf_fences");
    conformance::syncobj_timeline(&Host).expect("syncobj_timeline");
}

/// Bytes written through a udmabuf's mapping inside a write bracket read back through the memfd.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_write_inside_the_bracket_reads_back_through_the_memfd() {
    let w = Host;
    let os = w.os();
    let fd = os.memfd_create(c"bracket", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING).expect("memfd_create");
    w.fs().set_len(&fd, PAGE as u64).expect("set_len");
    os.add_seals(&fd, Seals::SHRINK).expect("add_seals");
    let buf = match os.udmabuf_create(&fd, 0..PAGE) {
        Ok(buf) => buf,
        Err(e) => {
            eprintln!("skipped: /dev/udmabuf: {e}");
            return;
        }
    };
    let map = os.mmap_file(&buf, 0, PAGE, Prot::READ_WRITE, MapFlags::SHARED).expect("mmap of the dma-buf");
    let access = CpuAccess::start(os, &buf, SyncAccess::Write).expect("start");
    // SAFETY: the mapping is a page, writable, held by this test alone, no reference into it.
    unsafe { map.as_ptr().wrapping_add(11).write_volatile(0x42) };
    access.end().expect("end");
    let memfd_map = os.mmap_file(&fd, 0, PAGE, Prot::READ, MapFlags::SHARED).expect("mmap of the memfd");
    // SAFETY: as above, read only.
    assert_eq!(unsafe { memfd_map.as_ptr().wrapping_add(11).read_volatile() }, 0x42);
    let info = os.dma_buf_info(&buf).expect("dma_buf_info");
    assert_eq!((info.exporter.as_str(), info.size), ("udmabuf", PAGE as u64));
    // Two descriptors of one buffer have one inode.
    let again = DmaBuf::from_exported(os.dup(buf.descriptor()).expect("dup"), PAGE);
    assert_eq!(os.dma_buf_info(&again).expect("dma_buf_info").inode, info.inode);
}

/// A timeline point waited for with a deadline answers "not yet" at the deadline, and at once
/// once another thread signals it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_wait_by_ends_at_its_deadline_or_at_the_signal() {
    let w = Host;
    let os = w.os();
    let obj = match os.syncobj_create(Path::new(NODE), false) {
        Ok(obj) => obj,
        Err(e) => {
            eprintln!("skipped: {NODE}: {e}");
            return;
        }
    };
    let start = Instant::now();
    assert_eq!(os.syncobj_wait_by(&obj, 1, w.clock().now() + Duration::from_millis(20)).expect("wait_by"), None);
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(20) && waited < Duration::from_millis(500), "{waited:?}");
    thread::scope(|s| {
        s.spawn(|| {
            thread::sleep(Duration::from_millis(10));
            Host.os().syncobj_signal(&obj, 1).expect("signal");
        });
        assert_eq!(os.syncobj_wait_by(&obj, 1, w.clock().now() + Duration::from_secs(5)).expect("wait_by"), Some(()));
    });
    // A point lower than the last is refused before the call.
    assert_eq!(os.syncobj_signal(&obj, 1).expect_err("a lower point").kind(), ErrorKind::InvalidInput);
    // Binary form: a fresh signalled syncobj has its fence at point 0.
    let binary = os.syncobj_create(Path::new(NODE), true).expect("create");
    assert!(os.syncobj_wait(&binary, 0).expect("wait"));
}

/// A VFIO type 1 container with no group and no IOMMU set refuses a map and an unmap
/// (`EINVAL`), on this machine's `/dev/vfio/vfio`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_container_with_no_iommu_refuses_a_map() {
    let os = Host.os();
    let Ok(file) = File::options().read(true).write(true).open("/dev/vfio/vfio") else {
        eprintln!("skipped: /dev/vfio/vfio cannot be opened here");
        return;
    };
    let container = os.adopt_fd(OwnedFd::from(file)).map_err(|e| e.error).expect("adopt_fd");
    let m = os.mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // SAFETY: `container` is `/dev/vfio/vfio`, opened just above; with no IOMMU set the kernel
    // maps nothing, so no device reaches the page.
    let mapped = unsafe { os.vfio_map_dma(&container, &m, 0..PAGE, 0x10_0000, VfioDmaFlags::READ | VfioDmaFlags::WRITE) };
    // SAFETY: as above.
    let unmapped = unsafe { os.vfio_unmap_dma(&container, 0x10_0000, PAGE as u64) };
    assert_eq!(
        (mapped.map_err(|e| e.raw_os_error()), unmapped.map_err(|e| e.raw_os_error())),
        (Err(Some(libc::EINVAL)), Err(Some(libc::EINVAL)))
    );
}

/// A map asked with a flag beyond `READ` and `WRITE` (`VFIO_DMA_MAP_FLAG_VADDR`, which re-points a
/// live map) is refused `EINVAL` before any request: on `/dev/null`, where the request itself
/// would answer `ENOTTY`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_map_with_another_flag_is_refused_first() {
    let os = Host.os();
    let null = os.adopt_fd(OwnedFd::from(File::open("/dev/null").expect("/dev/null"))).map_err(|e| e.error).expect("adopt_fd");
    let m = os.mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let vaddr = VfioDmaFlags::from_bits_retain(VfioDmaFlags::READ.bits() | 1 << 2);
    // SAFETY: `/dev/null` maps nothing for any device: a refused call and an `ENOTTY` both leave
    // the page untouched.
    let refused = unsafe { os.vfio_map_dma(&null, &m, 0..PAGE, 0x10_0000, vaddr) };
    // SAFETY: as above.
    let asked = unsafe { os.vfio_map_dma(&null, &m, 0..PAGE, 0x10_0000, VfioDmaFlags::READ) };
    assert_eq!(
        (refused.map_err(|e| e.raw_os_error()), asked.map_err(|e| e.raw_os_error())),
        (Err(Some(libc::EINVAL)), Err(Some(libc::ENOTTY)))
    );
}

/// `_IO(';', 100 + n)`: VFIO's request `n`.
const fn vfio_io(n: u64) -> u64 {
    (b';' as u64) << 8 | (100 + n)
}
/// `VFIO_SET_IOMMU`.
const VFIO_SET_IOMMU: u64 = vfio_io(2);
/// `VFIO_GROUP_GET_STATUS`.
const VFIO_GROUP_GET_STATUS: u64 = vfio_io(3);
/// `VFIO_GROUP_SET_CONTAINER`.
const VFIO_GROUP_SET_CONTAINER: u64 = vfio_io(4);
/// `VFIO_TYPE1v2_IOMMU`.
const VFIO_TYPE1V2_IOMMU: libc::c_ulong = 3;
/// `VFIO_GROUP_FLAGS_VIABLE`.
const VFIO_GROUP_FLAGS_VIABLE: u32 = 1;

/// A VFIO type 1 container over a real IOMMU group maps an anonymous mapping for the device and
/// unmaps it, answering the bytes unmapped; a second map at the same address is `EEXIST`. It runs
/// when `WORLDPORTS_VFIO_GROUP` names a group's node the user can open,
/// and says it is skipped otherwise.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_container_over_a_group_maps_and_unmaps() {
    use std::os::fd::AsRawFd;
    const IOVA: u64 = 0x10_0000;
    let Some(group) = std::env::var_os("WORLDPORTS_VFIO_GROUP") else {
        eprintln!("skipped: set WORLDPORTS_VFIO_GROUP to a VFIO group's node");
        return;
    };
    let os = Host.os();
    let open = |path: &Path| File::options().read(true).write(true).open(path).expect("a VFIO node");
    let number = Path::new(&group).file_name().expect("a group's node");
    let devices = Path::new("/sys/kernel/iommu_groups").join(number).join("devices");
    let name = fs::read_dir(devices).expect("the group's devices").next().expect("a device").expect("an entry").file_name();
    let (container, group) = (open(Path::new("/dev/vfio/vfio")), open(Path::new(&group)));
    let mut status = [8u32, 0];
    // SAFETY: `VFIO_GROUP_GET_STATUS` writes the `struct vfio_group_status` (`argsz`, `flags`)
    // given, live for the call.
    assert_eq!(unsafe { libc::ioctl(group.as_raw_fd(), VFIO_GROUP_GET_STATUS, status.as_mut_ptr()) }, 0, "group status");
    assert_eq!(
        status[1] & VFIO_GROUP_FLAGS_VIABLE,
        VFIO_GROUP_FLAGS_VIABLE,
        "the group is viable: every device of it is bound to vfio-pci"
    );
    let fd = container.as_raw_fd();
    // SAFETY: `VFIO_GROUP_SET_CONTAINER` reads the container's descriptor number, live for the call.
    assert_eq!(unsafe { libc::ioctl(group.as_raw_fd(), VFIO_GROUP_SET_CONTAINER, &raw const fd) }, 0, "set container");
    // SAFETY: `VFIO_SET_IOMMU` takes the IOMMU type by value (`VFIO_TYPE1v2_IOMMU`).
    assert_eq!(unsafe { libc::ioctl(fd, VFIO_SET_IOMMU, VFIO_TYPE1V2_IOMMU) }, 0, "set iommu");
    let container = os.adopt_fd(OwnedFd::from(container)).map_err(|e| e.error).expect("adopt_fd");
    let len = 16 * PAGE;
    let m = os.mmap_anon(len, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // SAFETY: the group's device is bound to vfio-pci and never started (no device file is
    // opened), so nothing makes it write the pages, which no reference points into.
    let mapped = unsafe { os.vfio_map_dma(&container, &m, 0..len, IOVA, VfioDmaFlags::READ | VfioDmaFlags::WRITE) };
    // SAFETY: as above.
    let again = unsafe { os.vfio_map_dma(&container, &m, 0..len, IOVA, VfioDmaFlags::READ) };
    // SAFETY: as above; the unmap ends the device's reach before the mapping drops.
    let unmapped = unsafe { os.vfio_unmap_dma(&container, IOVA, len as u64) };
    assert_eq!(
        (mapped.map_err(|e| e.raw_os_error()), again.map_err(|e| e.raw_os_error()), unmapped.map_err(|e| e.raw_os_error())),
        (Ok(()), Err(Some(libc::EEXIST)), Ok(len as u64))
    );
    os_vfio::answers_its_shape(&group, &name);
}
