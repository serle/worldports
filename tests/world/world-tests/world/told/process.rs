//! Every call of the system calls part about the process, its descriptors, its limits and its
//! scheduling, and the device calls, each made once at a site.

use std::{
    ffi::{c_int, c_void},
    fs::File,
    os::fd::IntoRawFd,
    ptr,
    time::Duration,
};

use worldports::{
    DflIrq, IoasMapFlags, IommuOption, Leak, MapFlags, MemfdFlags, Prot, Register, RlimitResource, SchedPolicy, StatusFlag, VfioDmaFlags, WallClockId, World, conformance::Breach, os_calls, prelude::*,
};

use super::{Lines, told};

const PAGE: usize = 4096;

/// A helper's body: it returns at once, touching no memory of the caller's, no thread-local and no
/// lock, so it is sound on a stack of its own.
extern "C" fn nothing(_: *mut c_void) -> c_int {
    0
}

/// The process's identities, a descriptor's copies and flags, the limits, the per-thread settings
/// and the scheduler's, each set to what it already is; its answer is the lines the calls were made
/// on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn process<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let me = told!(lines, w, os_calls::Getpid, getpid());
    let _ = told!(lines, w, os_calls::Getppid, getppid());
    let _ = told!(lines, w, os_calls::Gettid, gettid());
    let group = told!(lines, w, os_calls::Getpgrp, getpgrp());
    let _ = told!(lines, w, os_calls::Getpgid, getpgid(me));
    let _ = told!(lines, w, os_calls::Setpgid, setpgid(me, group));
    let _ = told!(lines, w, os_calls::PidfdOpen, pidfd_open(me));
    let _ = told!(lines, w, os_calls::ProcessExists, process_exists(me));
    let _ = told!(lines, w, os_calls::Geteuid, geteuid());
    let _ = told!(lines, w, os_calls::Getuid, getuid());
    let _ = told!(lines, w, os_calls::Uname, uname());
    let _ = told!(lines, w, os_calls::Capget, capget());
    let _ = told!(lines, w, os_calls::ClockGettime, clock_gettime(WallClockId::Realtime));
    let _ = told!(lines, w, os_calls::Umask, umask());

    let fd = w.os().memfd_create(c"told-once", MemfdFlags::CLOEXEC).expect("memfd_create");
    let copy = told!(lines, w, os_calls::Dup, dup(&fd)).expect("dup");
    let _ = told!(lines, w, os_calls::DupCloexec, dup_cloexec(&fd));
    let _ = told!(lines, w, os_calls::FcntlGetfl, fcntl_getfl(&fd));
    let _ = told!(lines, w, os_calls::FcntlSetfl, fcntl_setfl(&fd, StatusFlag::NonBlock, true));
    let _ = told!(lines, w, os_calls::FcntlGetfd, fcntl_getfd(&fd));
    let _ = told!(lines, w, os_calls::KcmpFile, kcmp_file(&fd, &copy));
    let number = File::open("/dev/null").expect("/dev/null").into_raw_fd();
    let _ = told!(lines, w, os_calls::KcmpFileNumber, kcmp_file_number(&fd, number));
    let _ = told!(lines, w, os_calls::DupCloexecFrom, dup_cloexec_from(&fd, 64));
    // SAFETY: the number was given up just above, and nothing else holds it.
    drop(unsafe { told!(lines, w, os_calls::AdoptFdNumber, adopt_fd_number(number)) });

    if let Ok(core) = told!(lines, w, os_calls::Getrlimit, getrlimit(RlimitResource::Core)) {
        let _ = told!(lines, w, os_calls::Setrlimit, setrlimit(RlimitResource::Core, core));
    }
    let _ = told!(lines, w, os_calls::PrctlSetPdeathsig, prctl_set_pdeathsig(None));
    let _ = told!(lines, w, os_calls::PrctlSetName, prctl_set_name(c"spx-quotes"));
    let _ = told!(lines, w, os_calls::PrctlSetMemoryMerge, prctl_set_memory_merge(false));
    let _ = told!(lines, w, os_calls::PrctlGetMemoryMerge, prctl_get_memory_merge());
    let _ = told!(lines, w, os_calls::PrctlSetThpDisable, prctl_set_thp_disable(false));
    let _ = told!(lines, w, os_calls::PrctlGetThpDisable, prctl_get_thp_disable());
    let _ = told!(lines, w, os_calls::PthreadSelf, pthread_self());

    if let Ok(set) = told!(lines, w, os_calls::SchedGetaffinity, sched_getaffinity(None)) {
        let _ = told!(lines, w, os_calls::SchedSetaffinity, sched_setaffinity(None, &set));
    }
    let _ = told!(lines, w, os_calls::SchedGetscheduler, sched_getscheduler(None));
    let _ = told!(lines, w, os_calls::SchedSetscheduler, sched_setscheduler(None, SchedPolicy::Other, 0));
    let _ = told!(lines, w, os_calls::SchedGetcpu, sched_getcpu());
    let _ = told!(lines, w, os_calls::Setpriority, setpriority(None, 0));

    // The page of this thread's stack that holds a local.
    if let Ok(stack) = told!(lines, w, os_calls::PthreadGetattrNp, pthread_getattr_np()) {
        let local = 0_u8;
        let page = ((&raw const local).addr() & !(PAGE - 1)) - stack.addr;
        let _ = told!(lines, w, os_calls::MlockStack, mlock_stack(&stack, page..page + PAGE));
        let _ = told!(lines, w, os_calls::MincoreStack, mincore_stack(&stack, page..page + PAGE, &mut [0; 1]));
        let _ = told!(lines, w, os_calls::MunlockStack, munlock_stack(&stack, page..page + PAGE));
    }

    let stack = w.os().mmap_anon(64 << 10, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let far = w.clock().now() + Duration::from_secs(60);
    // SAFETY: `stack` is this program's alone, and is unmapped only once the wait below has reaped
    // the helper; `nothing` is sound on it (its doc).
    if let Ok(helper) = unsafe { told!(lines, w, os_calls::CloneVm, clone_vm(nothing, ptr::null_mut(), &stack, Default::default())) } {
        let reaped = told!(lines, w, os_calls::WaitpidWallBy, waitpid_wall_by(helper, far));
        // Reaped above, so there is no such child to wait for.
        let _ = told!(lines, w, os_calls::WaitpidWall, waitpid_wall(helper));
        if !matches!(reaped, Ok(Some(_))) {
            // The helper may still be running on the stack: it is kept for the process.
            stack.leak();
        }
    }
    Ok(lines.text())
}

/// The device calls, on a descriptor that is no device: a memfd is no `/dev/iommu` and no DFL port,
/// so the kernel refuses each (`ENOTTY`) before it reaches any memory. Its answer is the lines the
/// calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn devices<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let not_a_device = w.os().memfd_create(c"not-a-device", MemfdFlags::CLOEXEC).expect("memfd_create");
    let m = w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::IommufdOption, iommufd_option(&not_a_device, IommuOption::HugePages, 0, None)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::IommufdIovaRanges, iommufd_iova_ranges(&not_a_device, 0)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::IommufdMap, iommufd_map(&not_a_device, 0, &m, 0..PAGE, 0, IoasMapFlags::READABLE)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::IommufdUnmap, iommufd_unmap(&not_a_device, 0, 0, PAGE as u64)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflPortDmaMap, dfl_port_dma_map(&not_a_device, &m, 0..PAGE)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflPortDmaUnmap, dfl_port_dma_unmap(&not_a_device, 0)) };
    // SAFETY: refused by the kernel, as above: a memfd is no VFIO container or device either.
    let _ = unsafe { told!(lines, w, os_calls::VfioMapDma, vfio_map_dma(&not_a_device, &m, 0..PAGE, 0, VfioDmaFlags::READ)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioUnmapDma, vfio_unmap_dma(&not_a_device, 0, PAGE as u64)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe {
        told!(
            lines,
            w,
            os_calls::IommufdMapFile,
            iommufd_map_file(&not_a_device, 0, &not_a_device, 0..PAGE as u64, 0, IoasMapFlags::READABLE)
        )
    };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe {
        told!(
            lines,
            w,
            os_calls::VfioDeviceDmaBuf,
            vfio_device_dma_buf(&not_a_device, 0, &[0..PAGE as u64, PAGE as u64..2 * PAGE as u64])
        )
    };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::IommufdIoasAlloc, iommufd_ioas_alloc(&not_a_device)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioBindIommufd, vfio_bind_iommufd(&not_a_device, &not_a_device)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioAttachIommufd, vfio_attach_iommufd(&not_a_device, 0)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioDeviceInfo, vfio_device_info(&not_a_device)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioRegionInfo, vfio_region_info(&not_a_device, 0)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioIrqInfo, vfio_irq_info(&not_a_device, 2)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioSetIrqs, vfio_set_irqs(&not_a_device, 2, 0, &[Some(&not_a_device), None])) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioUnmaskIrqs, vfio_unmask_irqs(&not_a_device, 0, 0, 1)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::VfioDeviceReset, vfio_device_reset(&not_a_device)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflPortInfo, dfl_port_info(&not_a_device)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflPortRegionInfo, dfl_port_region_info(&not_a_device, 0)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflPortReset, dfl_port_reset(&not_a_device)) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflPortSetIrqs, dfl_port_set_irqs(&not_a_device, DflIrq::User, 0, &[Some(&not_a_device), None])) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { told!(lines, w, os_calls::DflFmePortPr, dfl_fme_port_pr(&not_a_device, 0, &[0; 8])) };
    // SAFETY: `m` is this program's own page, mapped readable and writable, which nothing refers to.
    let narrow = unsafe { Register::<u32>::new(&m, 0) }.expect("a word of the page");
    // SAFETY: as above.
    let wide = unsafe { Register::<u64>::new(&m, 8) }.expect("a word of the page");
    let _ = told!(lines, w, os_calls::MmioRead32, mmio_read32(narrow));
    let _ = told!(lines, w, os_calls::MmioRead64, mmio_read64(wide));
    told!(lines, w, os_calls::MmioWrite32, mmio_write32(narrow, 1));
    told!(lines, w, os_calls::MmioWrite64, mmio_write64(wide, 1));
    Ok(lines.text())
}
