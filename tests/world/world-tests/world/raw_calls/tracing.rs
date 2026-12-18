//! `Tracing`: a kernel that files every method it is asked for under the typed call under way,
//! and can refuse one.

use core::{
    cell::RefCell,
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    num::NonZeroUsize,
    ops::Range,
    ptr::NonNull,
    time::Duration,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, IoSlice, IoSliceMut},
    net::SocketAddr,
    os::fd::{BorrowedFd, OwnedFd, RawFd},
    panic,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use super::{tracing_sharing::sharing_overrides, tracing_vfio::vfio_overrides};
use worldports::{
    AltStack, CapSet, CloneVm, Cns, CpuSet, Dcb, DeviceRegion, DevmemFragment, DevmemTokens, DflIrq, DflPortInfo, EncryptionKey, EncryptionPolicy, EthtoolChannels, EthtoolDrvInfo, EthtoolRingSizes,
    EthtoolTsInfo, EventfdFlags, ExitStatus, FallocateFlags, FileFlags, FileTimes, GetrandomFlags, IdentifyPage, Interface, IoasMapFlags, IommuOption, IovaRanges, KeyStatus, Link, MapFlags, MaskHow,
    MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, Metadata, MlockAllFlags, MoveFlags, MsyncFlags, NetAddr, NetdevQueue, NodeMask, PageScan, PageScanReport, Pgid, PhcOffset, PhcTime, Pid, Prot,
    Pthread, QueueBindings, QueueType, RdmaDev, RdmaSys, Reach, RecvMsg, RenameFlags, Rlimit, RlimitResource, RwFlags, SchedPolicy, SendMsg, Shutdown, SigAction, Signal, SignalSet, SockOpt,
    SocketDomain, SocketKind, StatFs, Statx, StatxMask, SyncRangeFlags, ThreadMemPolicy, ThreadStack, Tid, TxReport, Uname, VfioDeviceInfo, VfioDmaFlags, VfioIrqInfo, Vma, WallClockId, WallTime,
    XdpBind,
};
use worldports_host::{
    EpollCtl, Fcntl, Kernel, Leaked, Linux, NameLookup, Prctl, RawCall, RingMemory, RingParams, RingRegister, SiteObserver, SpawnPlan, TypedCall, XdpRing, ZcrxRegistered, ZcrxRequest,
};

thread_local! {
    /// The typed calls under way on this thread, innermost last.
    static UNDER_WAY: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// Where a raw call made outside any typed call is filed: a resource's release.
pub(super) const RELEASE: &str = "(release)";

/// Files each method called under the typed call under way on its thread (or [`RELEASE`]); with a
/// fault, refuses that method the first time that typed call makes it (with `EIO`, instead of
/// the call), and stops the run when the typed call ends.
#[derive(Clone, Default)]
pub(super) struct Tracing {
    seen: Arc<Mutex<BTreeMap<&'static str, BTreeSet<RawCall>>>>,
    fault: Option<(&'static str, RawCall)>,
    pub(super) fired: Arc<AtomicBool>,
}

/// The payload that ends a run once its fault's typed call has answered.
pub(super) struct Stopped;

impl Tracing {
    pub(super) fn failing(entry: &'static str, method: RawCall) -> Self {
        Self {
            fault: Some((entry, method)),
            ..Self::default()
        }
    }
    fn under_way() -> &'static str {
        UNDER_WAY.with_borrow(|u| u.last().copied()).unwrap_or(RELEASE)
    }
    fn saw(&self, method: RawCall) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).entry(Self::under_way()).or_default().insert(method);
    }
    /// A hook (`leak`, `hand_over`) makes no real call: it files the typed call under way alone.
    fn saw_hook(&self) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).entry(Self::under_way()).or_default();
    }
    fn fault(&self, method: RawCall) -> io::Result<()> {
        if self.fault == Some((Self::under_way(), method)) && !self.fired.swap(true, Relaxed) {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    }
    /// Files `method`, then refuses it if it is this run's fault.
    fn call(&self, method: RawCall) -> io::Result<()> {
        self.saw(method);
        self.fault(method)
    }
    pub(super) fn seen(&self) -> BTreeMap<&'static str, BTreeSet<RawCall>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl SiteObserver for Tracing {}
// SAFETY: every call is `Linux`'s, after it is filed, or refused with an `Err` instead of the call.
unsafe impl Kernel for Tracing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        // The other calls are asked about before their own method files them.
        let filed_here = matches!(
            call,
            RawCall::StdFile | RawCall::StdEnv | RawCall::DynamicLinker | RawCall::Ppoll | RawCall::EpollWait | RawCall::IoUringEnter | RawCall::FutexWait | RawCall::Spin | RawCall::Clone3
        );
        !filed_here || self.call(call).is_ok()
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        // A release inside a typed call is that call's own: what it makes is filed under the call.
        UNDER_WAY.with_borrow_mut(|u| if u.is_empty() || !call.must_run() { u.push(call.entry()) } else { u.push(u[u.len() - 1]) });
        Ok(())
    }
    fn leave(&self, call: &TypedCall<'_>, _: Result<(), &io::Error>) {
        UNDER_WAY.with_borrow_mut(|u| u.pop());
        if self.fired.load(Relaxed) && self.fault.is_some_and(|(e, _)| e == call.entry()) {
            panic::panic_any(Stopped);
        }
    }
    fn leak(&self, _: Leaked<'_>) {
        self.saw_hook();
    }
    fn hand_over(&self, _: BorrowedFd<'_>) -> io::Result<()> {
        self.saw_hook();
        Ok(())
    }
    unsafe fn mmap(&self, addr: Option<NonNull<u8>>, len: NonZeroUsize, prot: Prot, flags: MapFlags, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
        self.call(RawCall::Mmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.mmap(addr, len, prot, flags, fd, offset) }
    }
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        self.call(RawCall::Munmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.munmap(addr, len) }
    }
    unsafe fn mprotect(&self, addr: NonNull<u8>, len: usize, prot: Prot) -> io::Result<()> {
        self.call(RawCall::Mprotect)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.mprotect(addr, len, prot) }
    }
    unsafe fn madvise(&self, addr: NonNull<u8>, len: usize, advice: c_int) -> io::Result<()> {
        self.call(RawCall::Madvise)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.madvise(addr, len, advice) }
    }
    unsafe fn process_madvise(&self, pidfd: BorrowedFd<'_>, ranges: &[(usize, usize)], advice: c_int) -> io::Result<usize> {
        self.call(RawCall::ProcessMadvise)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.process_madvise(pidfd, ranges, advice) }
    }
    fn msync(&self, addr: NonNull<u8>, len: usize, flags: MsyncFlags) -> io::Result<()> {
        self.call(RawCall::Msync)?;
        Linux.msync(addr, len, flags)
    }
    fn mseal(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.call(RawCall::Mseal)?;
        Linux.mseal(addr, len)
    }
    fn mincore(&self, addr: NonNull<u8>, len: usize, out: &mut [u8]) -> io::Result<()> {
        self.call(RawCall::Mincore)?;
        Linux.mincore(addr, len, out)
    }
    fn mlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.call(RawCall::Mlock)?;
        Linux.mlock(addr, len)
    }
    fn mlock2(&self, addr: NonNull<u8>, len: usize, on_fault: bool) -> io::Result<()> {
        self.call(RawCall::Mlock2)?;
        Linux.mlock2(addr, len, on_fault)
    }
    fn munlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.call(RawCall::Munlock)?;
        Linux.munlock(addr, len)
    }
    fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()> {
        self.call(RawCall::Mlockall)?;
        Linux.mlockall(flags)
    }
    fn munlockall(&self) -> io::Result<()> {
        self.call(RawCall::Munlockall)?;
        Linux.munlockall()
    }
    fn mbind(&self, addr: NonNull<u8>, len: usize, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()> {
        self.call(RawCall::Mbind)?;
        Linux.mbind(addr, len, policy, nodes, flags)
    }
    fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
        self.call(RawCall::SetMempolicy)?;
        Linux.set_mempolicy(policy, flags, nodes)
    }
    fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy> {
        self.call(RawCall::GetMempolicy)?;
        Linux.get_mempolicy()
    }
    fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()> {
        self.call(RawCall::MovePages)?;
        Linux.move_pages(pid, pages, nodes, status, flags)
    }
    fn pagemap_scan(&self, base: usize, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
        self.call(RawCall::PagemapScan)?;
        Linux.pagemap_scan(base, range, scan)
    }
    fn default_huge_page(&self) -> Option<usize> {
        self.saw(RawCall::DefaultHugePage);
        Linux.default_huge_page()
    }
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
        self.call(RawCall::MemfdCreate)?;
        Linux.memfd_create(name, flags)
    }
    fn memfd_secret(&self) -> io::Result<OwnedFd> {
        self.call(RawCall::MemfdSecret)?;
        Linux.memfd_secret()
    }
    fn ftruncate(&self, fd: BorrowedFd<'_>, len: u64) -> io::Result<()> {
        self.call(RawCall::Ftruncate)?;
        Linux.ftruncate(fd, len)
    }
    fn fcntl(&self, fd: BorrowedFd<'_>, command: Fcntl) -> io::Result<i32> {
        self.call(RawCall::Fcntl)?;
        Linux.fcntl(fd, command)
    }
    fn dup(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.call(RawCall::Dup)?;
        Linux.dup(fd)
    }
    fn dup_cloexec(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.call(RawCall::DupCloexec)?;
        Linux.dup_cloexec(fd)
    }
    fn kcmp_file(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<Ordering> {
        self.call(RawCall::KcmpFile)?;
        Linux.kcmp_file(a, b)
    }
    fn dup_cloexec_from(&self, fd: BorrowedFd<'_>, floor: RawFd) -> io::Result<OwnedFd> {
        self.call(RawCall::DupCloexecFrom)?;
        Linux.dup_cloexec_from(fd, floor)
    }
    fn kcmp_file_number(&self, a: BorrowedFd<'_>, b: RawFd) -> io::Result<Ordering> {
        self.call(RawCall::KcmpFileNumber)?;
        Linux.kcmp_file_number(a, b)
    }
    fn close(&self, fd: OwnedFd) -> io::Result<()> {
        self.call(RawCall::Close)?;
        Linux.close(fd)
    }
    fn eventfd2(&self, initial: u32, flags: EventfdFlags) -> io::Result<OwnedFd> {
        self.call(RawCall::Eventfd2)?;
        Linux.eventfd2(initial, flags)
    }
    fn read(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<usize> {
        self.call(RawCall::Read)?;
        Linux.read(fd, buf)
    }
    fn write(&self, fd: BorrowedFd<'_>, buf: &[u8]) -> io::Result<usize> {
        self.call(RawCall::Write)?;
        Linux.write(fd, buf)
    }
    fn openat(&self, dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int, mode: u32) -> io::Result<OwnedFd> {
        self.call(RawCall::Openat)?;
        Linux.openat(dir, path, flags, mode)
    }
    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        self.saw(RawCall::ClockGettime);
        Linux.clock_gettime(clock)
    }
    fn getpid(&self) -> Pid {
        self.saw(RawCall::Getpid);
        Linux.getpid()
    }
    fn getppid(&self) -> Pid {
        self.saw(RawCall::Getppid);
        Linux.getppid()
    }
    fn gettid(&self) -> Tid {
        self.saw(RawCall::Gettid);
        Linux.gettid()
    }
    fn getpgid(&self, pid: Pid) -> io::Result<Pgid> {
        self.call(RawCall::Getpgid)?;
        Linux.getpgid(pid)
    }
    fn getpgrp(&self) -> Pgid {
        self.saw(RawCall::Getpgrp);
        Linux.getpgrp()
    }
    fn setpgid(&self, pid: Pid, pgid: Pgid) -> io::Result<()> {
        self.call(RawCall::Setpgid)?;
        Linux.setpgid(pid, pgid)
    }
    fn pidfd_open(&self, pid: Pid) -> io::Result<OwnedFd> {
        self.call(RawCall::PidfdOpen)?;
        Linux.pidfd_open(pid)
    }
    fn pidfd_open_thread(&self, tid: Tid) -> io::Result<OwnedFd> {
        self.call(RawCall::PidfdOpenThread)?;
        Linux.pidfd_open_thread(tid)
    }
    fn sched_yield(&self) {
        self.saw(RawCall::SchedYield);
        Linux.sched_yield();
    }
    fn kill(&self, pid: Pid, signal: Signal) -> io::Result<()> {
        self.call(RawCall::Kill)?;
        Linux.kill(pid, signal)
    }
    fn prctl(&self, option: Prctl) -> io::Result<i32> {
        self.call(RawCall::Prctl)?;
        Linux.prctl(option)
    }
    fn pthread_self(&self) -> Pthread {
        self.saw(RawCall::PthreadSelf);
        Linux.pthread_self()
    }
    fn pthread_getattr_np(&self) -> io::Result<ThreadStack> {
        self.call(RawCall::PthreadGetattrNp)?;
        Linux.pthread_getattr_np()
    }
    unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, top: NonNull<u8>, arg: *mut c_void, flags: CloneVm) -> io::Result<Pid> {
        self.call(RawCall::CloneVm)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.clone_vm(body, top, arg, flags) }
    }
    fn wait4(&self, pid: Pid) -> io::Result<Option<ExitStatus>> {
        self.call(RawCall::Wait4)?;
        Linux.wait4(pid)
    }
    fn pidfd_spawn(&self, plan: &SpawnPlan<'_>) -> io::Result<(OwnedFd, Option<Pid>)> {
        self.call(RawCall::PidfdSpawn)?;
        Linux.pidfd_spawn(plan)
    }
    fn pidfd_getpid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Pid> {
        self.call(RawCall::PidfdGetpid)?;
        Linux.pidfd_getpid(pidfd)
    }
    fn pipe2(&self) -> io::Result<(OwnedFd, OwnedFd)> {
        self.call(RawCall::Pipe2)?;
        Linux.pipe2()
    }
    fn waitid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
        self.call(RawCall::Waitid)?;
        Linux.waitid(pidfd)
    }
    fn pidfd_get_info(&self, pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
        self.call(RawCall::PidfdGetInfo)?;
        Linux.pidfd_get_info(pidfd)
    }
    fn pidfd_send_signal(&self, pidfd: BorrowedFd<'_>, signal: Signal) -> io::Result<()> {
        self.call(RawCall::PidfdSendSignal)?;
        Linux.pidfd_send_signal(pidfd, signal)
    }
    unsafe fn sigaction(&self, sig: Signal, action: Option<SigAction>) -> io::Result<SigAction> {
        self.call(RawCall::Sigaction)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.sigaction(sig, action) }
    }
    unsafe fn sigaltstack(&self, stack: Option<AltStack<'_>>) -> io::Result<()> {
        self.call(RawCall::Sigaltstack)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.sigaltstack(stack) }
    }
    fn pthread_sigmask(&self, how: MaskHow, set: SignalSet) -> io::Result<SignalSet> {
        self.call(RawCall::PthreadSigmask)?;
        Linux.pthread_sigmask(how, set)
    }
    fn killpg(&self, pgid: Pgid, sig: Signal) -> io::Result<()> {
        self.call(RawCall::Killpg)?;
        Linux.killpg(pgid, sig)
    }
    fn tgkill(&self, pid: Pid, tid: Tid, sig: Signal) -> io::Result<()> {
        self.call(RawCall::Tgkill)?;
        Linux.tgkill(pid, tid, sig)
    }
    fn exit(&self, code: u8) -> ! {
        self.saw(RawCall::Exit);
        Linux.exit(code)
    }
    fn uname(&self) -> io::Result<Uname> {
        self.call(RawCall::Uname)?;
        Linux.uname()
    }
    fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit> {
        self.call(RawCall::Getrlimit)?;
        Linux.getrlimit(resource)
    }
    fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()> {
        self.call(RawCall::Setrlimit)?;
        Linux.setrlimit(resource, limit)
    }
    fn geteuid(&self) -> u32 {
        self.saw(RawCall::Geteuid);
        Linux.geteuid()
    }
    fn getuid(&self) -> u32 {
        self.saw(RawCall::Getuid);
        Linux.getuid()
    }
    fn capget(&self) -> io::Result<CapSet> {
        self.call(RawCall::Capget)?;
        Linux.capget()
    }
    fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()> {
        self.call(RawCall::SchedSetaffinity)?;
        Linux.sched_setaffinity(pid, set)
    }
    fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet> {
        self.call(RawCall::SchedGetaffinity)?;
        Linux.sched_getaffinity(pid)
    }
    fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()> {
        self.call(RawCall::SchedSetscheduler)?;
        Linux.sched_setscheduler(pid, policy, priority)
    }
    fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy> {
        self.call(RawCall::SchedGetscheduler)?;
        Linux.sched_getscheduler(pid)
    }
    fn sched_getcpu(&self) -> io::Result<u32> {
        self.call(RawCall::SchedGetcpu)?;
        Linux.sched_getcpu()
    }
    fn setpriority(&self, pid: Pid, nice: i32) -> io::Result<()> {
        self.call(RawCall::Setpriority)?;
        Linux.setpriority(pid, nice)
    }
    fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize> {
        self.call(RawCall::Getrandom)?;
        Linux.getrandom(buf, flags)
    }
    unsafe fn iommufd_option(&self, iommufd: BorrowedFd<'_>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
        self.call(RawCall::IommufdOption)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_option(iommufd, option, object_id, set) }
    }
    unsafe fn iommufd_iova_ranges(&self, iommufd: BorrowedFd<'_>, ioas_id: u32) -> io::Result<IovaRanges> {
        self.call(RawCall::IommufdIovaRanges)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_iova_ranges(iommufd, ioas_id) }
    }
    unsafe fn iommufd_map(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, user_va: usize, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
        self.call(RawCall::IommufdMap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_map(iommufd, ioas_id, user_va, length, iova, flags) }
    }
    unsafe fn udmabuf_create(&self, dev: BorrowedFd<'_>, memfd: BorrowedFd<'_>, offset: u64, size: u64) -> io::Result<OwnedFd> {
        self.call(RawCall::UdmabufCreate)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.udmabuf_create(dev, memfd, offset, size) }
    }
    unsafe fn udmabuf_create_list(&self, dev: BorrowedFd<'_>, items: &[(BorrowedFd<'_>, u64, u64)]) -> io::Result<OwnedFd> {
        self.call(RawCall::UdmabufCreateList)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.udmabuf_create_list(dev, items) }
    }
    sharing_overrides!();
    unsafe fn iommufd_unmap(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
        self.call(RawCall::IommufdUnmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_unmap(iommufd, ioas_id, iova, length) }
    }
    unsafe fn dfl_port_dma_map(&self, port: BorrowedFd<'_>, user_addr: usize, length: u64) -> io::Result<u64> {
        self.call(RawCall::DflPortDmaMap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.dfl_port_dma_map(port, user_addr, length) }
    }
    unsafe fn dfl_port_dma_unmap(&self, port: BorrowedFd<'_>, iova: u64) -> io::Result<()> {
        self.call(RawCall::DflPortDmaUnmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.dfl_port_dma_unmap(port, iova) }
    }
    vfio_overrides!();
    fn socket(&self, domain: SocketDomain, kind: SocketKind) -> io::Result<OwnedFd> {
        self.call(RawCall::Socket)?;
        Linux.socket(domain, kind)
    }
    fn socketpair(&self, kind: SocketKind) -> io::Result<(OwnedFd, OwnedFd)> {
        self.call(RawCall::Socketpair)?;
        Linux.socketpair(kind)
    }
    fn bind(&self, fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
        self.call(RawCall::Bind)?;
        Linux.bind(fd, addr)
    }
    fn listen(&self, fd: BorrowedFd<'_>, backlog: u32) -> io::Result<()> {
        self.call(RawCall::Listen)?;
        Linux.listen(fd, backlog)
    }
    fn accept4(&self, fd: BorrowedFd<'_>) -> io::Result<(OwnedFd, NetAddr)> {
        self.call(RawCall::Accept4)?;
        Linux.accept4(fd)
    }
    fn connect(&self, fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
        self.call(RawCall::Connect)?;
        Linux.connect(fd, addr)
    }
    fn sendto(&self, fd: BorrowedFd<'_>, buf: &[u8], to: Option<SocketAddr>) -> io::Result<usize> {
        self.call(RawCall::Sendto)?;
        Linux.sendto(fd, buf, to)
    }
    fn recvfrom(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<(usize, NetAddr)> {
        self.call(RawCall::Recvfrom)?;
        Linux.recvfrom(fd, buf)
    }
    fn sendmsg(&self, fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<usize> {
        self.call(RawCall::Sendmsg)?;
        Linux.sendmsg(fd, msg)
    }
    fn recvmsg(&self, fd: BorrowedFd<'_>, msg: &mut RecvMsg<'_>) -> io::Result<usize> {
        self.call(RawCall::Recvmsg)?;
        Linux.recvmsg(fd, msg)
    }
    fn sendmmsg(&self, fd: BorrowedFd<'_>, msgs: &[SendMsg<'_>]) -> io::Result<usize> {
        self.call(RawCall::Sendmmsg)?;
        Linux.sendmmsg(fd, msgs)
    }
    fn recvmmsg(&self, fd: BorrowedFd<'_>, msgs: &mut [RecvMsg<'_>]) -> io::Result<usize> {
        self.call(RawCall::Recvmmsg)?;
        Linux.recvmmsg(fd, msgs)
    }
    fn recv_errqueue(&self, fd: BorrowedFd<'_>) -> io::Result<TxReport> {
        self.call(RawCall::RecvErrqueue)?;
        Linux.recv_errqueue(fd)
    }
    fn getaddrinfo_a(&self, lookup: &NameLookup) -> io::Result<()> {
        self.call(RawCall::GetaddrinfoA)?;
        Linux.getaddrinfo_a(lookup)
    }
    fn gai_suspend(&self, lookup: &NameLookup, timeout: Duration) -> io::Result<()> {
        self.call(RawCall::GaiSuspend)?;
        Linux.gai_suspend(lookup, timeout)
    }
    fn gai_cancel(&self, lookup: &NameLookup) -> io::Result<bool> {
        self.call(RawCall::GaiCancel)?;
        Linux.gai_cancel(lookup)
    }
    fn getifaddrs(&self) -> io::Result<Vec<Interface>> {
        self.call(RawCall::Getifaddrs)?;
        Linux.getifaddrs()
    }
    fn if_nametoindex(&self, ifname: &str) -> io::Result<u32> {
        self.call(RawCall::IfNametoindex)?;
        Linux.if_nametoindex(ifname)
    }
    fn rtnl_getlink(&self, ifname: &str) -> io::Result<Link> {
        self.call(RawCall::RtnlGetlink)?;
        Linux.rtnl_getlink(ifname)
    }
    fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<EthtoolDrvInfo> {
        self.call(RawCall::EthtoolDrvinfo)?;
        Linux.ethtool_drvinfo(ifname)
    }
    fn ethtool_channels(&self, ifname: &str) -> io::Result<EthtoolChannels> {
        self.call(RawCall::EthtoolChannels)?;
        Linux.ethtool_channels(ifname)
    }
    fn ethtool_ring_sizes(&self, ifname: &str) -> io::Result<EthtoolRingSizes> {
        self.call(RawCall::EthtoolRingSizes)?;
        Linux.ethtool_ring_sizes(ifname)
    }
    fn ethtool_ts_info(&self, ifname: &str) -> io::Result<EthtoolTsInfo> {
        self.call(RawCall::EthtoolTsInfo)?;
        Linux.ethtool_ts_info(ifname)
    }
    fn rdma_sys_get(&self) -> io::Result<RdmaSys> {
        self.call(RawCall::RdmaSysGet)?;
        Linux.rdma_sys_get()
    }
    fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev> {
        self.call(RawCall::RdmaDevGet)?;
        Linux.rdma_dev_get(rdma_dev)
    }
    fn dcb_get(&self, ifname: &str) -> io::Result<Dcb> {
        self.call(RawCall::DcbGet)?;
        Linux.dcb_get(ifname)
    }
    fn phc_open(&self, index: u32) -> io::Result<OwnedFd> {
        self.call(RawCall::PhcOpen)?;
        Linux.phc_open(index)
    }
    fn phc_gettime(&self, fd: BorrowedFd<'_>) -> io::Result<PhcTime> {
        self.call(RawCall::PhcGettime)?;
        Linux.phc_gettime(fd)
    }
    unsafe fn phc_offset(&self, fd: BorrowedFd<'_>, samples: u8) -> io::Result<PhcOffset> {
        self.call(RawCall::PhcOffset)?;
        // SAFETY: the caller's contract, passed on.
        unsafe { Linux.phc_offset(fd, samples) }
    }
    fn epoll_create1(&self) -> io::Result<OwnedFd> {
        self.call(RawCall::EpollCreate1)?;
        Linux.epoll_create1()
    }
    fn epoll_ctl(&self, epfd: BorrowedFd<'_>, op: EpollCtl, fd: BorrowedFd<'_>, events: u32, data: u64) -> io::Result<()> {
        self.call(RawCall::EpollCtl)?;
        Linux.epoll_ctl(epfd, op, fd, events, data)
    }
    fn io_uring_setup(&self, entries: u32, params: &mut RingParams) -> io::Result<OwnedFd> {
        self.call(RawCall::IoUringSetup)?;
        Linux.io_uring_setup(entries, params)
    }
    fn io_uring_register(&self, ring: BorrowedFd<'_>, op: RingRegister<'_>) -> io::Result<u32> {
        self.call(RawCall::IoUringRegister)?;
        Linux.io_uring_register(ring, op)
    }
    unsafe fn io_uring_register_memory(&self, ring: BorrowedFd<'_>, op: RingMemory) -> io::Result<u32> {
        self.call(RawCall::IoUringRegisterMemory)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.io_uring_register_memory(ring, op) }
    }
    fn nvme_ns_id(&self, fd: BorrowedFd<'_>) -> io::Result<u32> {
        self.call(RawCall::NvmeNsId)?;
        Linux.nvme_ns_id(fd)
    }
    fn nvme_identify(&self, fd: BorrowedFd<'_>, nsid: u32, cns: Cns) -> io::Result<IdentifyPage> {
        self.call(RawCall::NvmeIdentify)?;
        Linux.nvme_identify(fd, nsid, cns)
    }
    fn getsockname(&self, fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
        self.call(RawCall::Getsockname)?;
        Linux.getsockname(fd)
    }
    fn getpeername(&self, fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
        self.call(RawCall::Getpeername)?;
        Linux.getpeername(fd)
    }
    fn shutdown(&self, fd: BorrowedFd<'_>, how: Shutdown) -> io::Result<()> {
        self.call(RawCall::Shutdown)?;
        Linux.shutdown(fd, how)
    }
    fn setsockopt(&self, fd: BorrowedFd<'_>, opt: SockOpt) -> io::Result<()> {
        self.call(RawCall::Setsockopt)?;
        Linux.setsockopt(fd, opt)
    }
    fn getsockopt(&self, fd: BorrowedFd<'_>, level: c_int, name: c_int, value: &mut [u8]) -> io::Result<usize> {
        self.call(RawCall::Getsockopt)?;
        Linux.getsockopt(fd, level, name, value)
    }
    fn xdp_socket(&self) -> io::Result<OwnedFd> {
        self.call(RawCall::XdpSocket)?;
        Linux.xdp_socket()
    }
    unsafe fn xdp_umem_reg(&self, fd: BorrowedFd<'_>, addr: NonNull<u8>, len: usize, chunk_size: u32, headroom: u32) -> io::Result<()> {
        self.call(RawCall::XdpUmemReg)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.xdp_umem_reg(fd, addr, len, chunk_size, headroom) }
    }
    fn xdp_ring_size(&self, fd: BorrowedFd<'_>, ring: XdpRing, entries: u32) -> io::Result<()> {
        self.call(RawCall::XdpRingSize)?;
        Linux.xdp_ring_size(fd, ring, entries)
    }
    fn xdp_bind(&self, fd: BorrowedFd<'_>, bind: &XdpBind, shared: Option<BorrowedFd<'_>>) -> io::Result<()> {
        self.call(RawCall::XdpBind)?;
        Linux.xdp_bind(fd, bind, shared)
    }
    fn send_fds(&self, socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
        self.call(RawCall::SendFds)?;
        Linux.send_fds(socket, fds, bytes)
    }
    fn recv_fds(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
        self.call(RawCall::RecvFds)?;
        Linux.recv_fds(socket, buf, max_fds)
    }
    fn recv_fds_into(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize, take: impl FnMut(OwnedFd)) -> io::Result<usize> {
        self.call(RawCall::RecvFdsInto)?;
        Linux.recv_fds_into(socket, buf, max_fds, take)
    }
    fn shm_open(&self, name: &CStr, create: bool) -> io::Result<OwnedFd> {
        self.call(RawCall::ShmOpen)?;
        Linux.shm_open(name, create)
    }
    fn shm_unlink(&self, name: &CStr) -> io::Result<()> {
        self.call(RawCall::ShmUnlink)?;
        Linux.shm_unlink(name)
    }
    fn fstat(&self, fd: BorrowedFd<'_>) -> io::Result<Metadata> {
        self.call(RawCall::Fstat)?;
        Linux.fstat(fd)
    }
    fn fstatfs(&self, fd: BorrowedFd<'_>) -> io::Result<StatFs> {
        self.call(RawCall::Fstatfs)?;
        Linux.fstatfs(fd)
    }
    fn pread(&self, fd: BorrowedFd<'_>, buf: &mut [u8], at: u64) -> io::Result<usize> {
        self.call(RawCall::Pread)?;
        Linux.pread(fd, buf, at)
    }
    fn pwrite(&self, fd: BorrowedFd<'_>, buf: &[u8], at: u64) -> io::Result<usize> {
        self.call(RawCall::Pwrite)?;
        Linux.pwrite(fd, buf, at)
    }
    fn preadv2(&self, fd: BorrowedFd<'_>, bufs: &mut [IoSliceMut<'_>], at: Option<u64>, flags: RwFlags) -> io::Result<usize> {
        self.call(RawCall::Preadv2)?;
        Linux.preadv2(fd, bufs, at, flags)
    }
    fn pwritev2(&self, fd: BorrowedFd<'_>, bufs: &[IoSlice<'_>], at: Option<u64>, flags: RwFlags) -> io::Result<usize> {
        self.call(RawCall::Pwritev2)?;
        Linux.pwritev2(fd, bufs, at, flags)
    }
    fn statx(&self, fd: BorrowedFd<'_>, mask: StatxMask) -> io::Result<Statx> {
        self.call(RawCall::Statx)?;
        Linux.statx(fd, mask)
    }
    fn fallocate(&self, fd: BorrowedFd<'_>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
        self.call(RawCall::Fallocate)?;
        Linux.fallocate(fd, mode, at, len)
    }
    fn renameat2(&self, from_dir: BorrowedFd<'_>, from: &Path, to_dir: BorrowedFd<'_>, to: &Path, flags: RenameFlags) -> io::Result<()> {
        self.call(RawCall::Renameat2)?;
        Linux.renameat2(from_dir, from, to_dir, to, flags)
    }
    fn ioctl_getflags(&self, fd: BorrowedFd<'_>) -> io::Result<FileFlags> {
        self.call(RawCall::IoctlGetflags)?;
        Linux.ioctl_getflags(fd)
    }
    fn ioctl_get_encryption_policy(&self, fd: BorrowedFd<'_>) -> io::Result<Option<EncryptionPolicy>> {
        self.call(RawCall::IoctlGetEncryptionPolicy)?;
        Linux.ioctl_get_encryption_policy(fd)
    }
    fn ioctl_get_encryption_key_status(&self, fd: BorrowedFd<'_>, key: &EncryptionKey) -> io::Result<KeyStatus> {
        self.call(RawCall::IoctlGetEncryptionKeyStatus)?;
        Linux.ioctl_get_encryption_key_status(fd, key)
    }
    fn utimensat(&self, fd: BorrowedFd<'_>, times: FileTimes) -> io::Result<()> {
        self.call(RawCall::Utimensat)?;
        Linux.utimensat(fd, times)
    }
    fn sync_file_range(&self, fd: BorrowedFd<'_>, at: u64, len: u64, flags: SyncRangeFlags) -> io::Result<()> {
        self.call(RawCall::SyncFileRange)?;
        Linux.sync_file_range(fd, at, len, flags)
    }
    fn fsync(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        self.call(RawCall::Fsync)?;
        Linux.fsync(fd)
    }
    fn fdatasync(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        self.call(RawCall::Fdatasync)?;
        Linux.fdatasync(fd)
    }
}
