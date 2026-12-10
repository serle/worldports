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
    os::fd::{BorrowedFd, OwnedFd},
    panic,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use worldports::{
    CapSet, CloneVm, CpuSet, Dcb, EncryptionKey, EncryptionPolicy, EthtoolChannels, EthtoolDrvInfo, EthtoolRingParam, EthtoolTsInfo, EventfdFlags, ExitStatus, FallocateFlags, FileFlags, FileTimes,
    GetrandomFlags, Interface, IoasMapFlags, IommuOption, IovaRanges, KeyStatus, Link, MapFlags, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, Metadata, MlockAllFlags, MoveFlags, MsyncFlags,
    NetAddr, NodeMask, PageScan, PageScanReport, Pgid, PhcOffset, PhcTime, Pid, Prot, Pthread, RdmaDev, RdmaSys, Reach, RecvMsg, RenameFlags, Rlimit, RlimitResource, RwFlags, SchedPolicy, SendMsg,
    Shutdown, Signal, SockOpt, SocketDomain, SocketKind, StatFs, Statx, StatxMask, SyncRangeFlags, ThreadMemPolicy, ThreadStack, Tid, TxStamp, Uname, WallClockId, WallTime,
};
use worldports_host::{EpollCtl, Fcntl, Kernel, Leaked, Linux, NameLookup, Prctl, RawCall, SiteObserver, SpawnPlan, TypedCall};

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
    pub(super) fn seen(&self) -> BTreeMap<&'static str, BTreeSet<RawCall>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl SiteObserver for Tracing {}
// SAFETY: every call is `Linux`'s, after it is filed, or refused with an `Err` instead of the call.
unsafe impl Kernel for Tracing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        UNDER_WAY.with_borrow_mut(|u| u.push(call.entry()));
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
        self.saw(RawCall::Mmap);
        self.fault(RawCall::Mmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.mmap(addr, len, prot, flags, fd, offset) }
    }
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        self.saw(RawCall::Munmap);
        self.fault(RawCall::Munmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.munmap(addr, len) }
    }
    unsafe fn mprotect(&self, addr: NonNull<u8>, len: usize, prot: Prot) -> io::Result<()> {
        self.saw(RawCall::Mprotect);
        self.fault(RawCall::Mprotect)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.mprotect(addr, len, prot) }
    }
    unsafe fn madvise(&self, addr: NonNull<u8>, len: usize, advice: c_int) -> io::Result<()> {
        self.saw(RawCall::Madvise);
        self.fault(RawCall::Madvise)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.madvise(addr, len, advice) }
    }
    unsafe fn process_madvise(&self, pidfd: BorrowedFd<'_>, ranges: &[(usize, usize)], advice: c_int) -> io::Result<usize> {
        self.saw(RawCall::ProcessMadvise);
        self.fault(RawCall::ProcessMadvise)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.process_madvise(pidfd, ranges, advice) }
    }
    fn msync(&self, addr: NonNull<u8>, len: usize, flags: MsyncFlags) -> io::Result<()> {
        self.saw(RawCall::Msync);
        self.fault(RawCall::Msync)?;
        Linux.msync(addr, len, flags)
    }
    fn mseal(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.saw(RawCall::Mseal);
        self.fault(RawCall::Mseal)?;
        Linux.mseal(addr, len)
    }
    fn mincore(&self, addr: NonNull<u8>, len: usize, out: &mut [u8]) -> io::Result<()> {
        self.saw(RawCall::Mincore);
        self.fault(RawCall::Mincore)?;
        Linux.mincore(addr, len, out)
    }
    fn mlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.saw(RawCall::Mlock);
        self.fault(RawCall::Mlock)?;
        Linux.mlock(addr, len)
    }
    fn mlock2(&self, addr: NonNull<u8>, len: usize, on_fault: bool) -> io::Result<()> {
        self.saw(RawCall::Mlock2);
        self.fault(RawCall::Mlock2)?;
        Linux.mlock2(addr, len, on_fault)
    }
    fn munlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.saw(RawCall::Munlock);
        self.fault(RawCall::Munlock)?;
        Linux.munlock(addr, len)
    }
    fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()> {
        self.saw(RawCall::Mlockall);
        self.fault(RawCall::Mlockall)?;
        Linux.mlockall(flags)
    }
    fn munlockall(&self) -> io::Result<()> {
        self.saw(RawCall::Munlockall);
        self.fault(RawCall::Munlockall)?;
        Linux.munlockall()
    }
    fn mbind(&self, addr: NonNull<u8>, len: usize, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()> {
        self.saw(RawCall::Mbind);
        self.fault(RawCall::Mbind)?;
        Linux.mbind(addr, len, policy, nodes, flags)
    }
    fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
        self.saw(RawCall::SetMempolicy);
        self.fault(RawCall::SetMempolicy)?;
        Linux.set_mempolicy(policy, flags, nodes)
    }
    fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy> {
        self.saw(RawCall::GetMempolicy);
        self.fault(RawCall::GetMempolicy)?;
        Linux.get_mempolicy()
    }
    fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()> {
        self.saw(RawCall::MovePages);
        self.fault(RawCall::MovePages)?;
        Linux.move_pages(pid, pages, nodes, status, flags)
    }
    fn pagemap_scan(&self, base: usize, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
        self.saw(RawCall::PagemapScan);
        self.fault(RawCall::PagemapScan)?;
        Linux.pagemap_scan(base, range, scan)
    }
    fn default_huge_page(&self) -> Option<usize> {
        self.saw(RawCall::DefaultHugePage);
        Linux.default_huge_page()
    }
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
        self.saw(RawCall::MemfdCreate);
        self.fault(RawCall::MemfdCreate)?;
        Linux.memfd_create(name, flags)
    }
    fn memfd_secret(&self) -> io::Result<OwnedFd> {
        self.saw(RawCall::MemfdSecret);
        self.fault(RawCall::MemfdSecret)?;
        Linux.memfd_secret()
    }
    fn ftruncate(&self, fd: BorrowedFd<'_>, len: u64) -> io::Result<()> {
        self.saw(RawCall::Ftruncate);
        self.fault(RawCall::Ftruncate)?;
        Linux.ftruncate(fd, len)
    }
    fn fcntl(&self, fd: BorrowedFd<'_>, command: Fcntl) -> io::Result<i32> {
        self.saw(RawCall::Fcntl);
        self.fault(RawCall::Fcntl)?;
        Linux.fcntl(fd, command)
    }
    fn dup(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.saw(RawCall::Dup);
        self.fault(RawCall::Dup)?;
        Linux.dup(fd)
    }
    fn dup_cloexec(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.saw(RawCall::DupCloexec);
        self.fault(RawCall::DupCloexec)?;
        Linux.dup_cloexec(fd)
    }
    fn kcmp_file(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<Ordering> {
        self.saw(RawCall::KcmpFile);
        self.fault(RawCall::KcmpFile)?;
        Linux.kcmp_file(a, b)
    }
    fn close(&self, fd: OwnedFd) -> io::Result<()> {
        self.saw(RawCall::Close);
        self.fault(RawCall::Close)?;
        Linux.close(fd)
    }
    fn eventfd2(&self, initial: u32, flags: EventfdFlags) -> io::Result<OwnedFd> {
        self.saw(RawCall::Eventfd2);
        self.fault(RawCall::Eventfd2)?;
        Linux.eventfd2(initial, flags)
    }
    fn read(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<usize> {
        self.saw(RawCall::Read);
        self.fault(RawCall::Read)?;
        Linux.read(fd, buf)
    }
    fn write(&self, fd: BorrowedFd<'_>, buf: &[u8]) -> io::Result<usize> {
        self.saw(RawCall::Write);
        self.fault(RawCall::Write)?;
        Linux.write(fd, buf)
    }
    fn openat(&self, dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int, mode: u32) -> io::Result<OwnedFd> {
        self.saw(RawCall::Openat);
        self.fault(RawCall::Openat)?;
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
        self.saw(RawCall::Getpgid);
        self.fault(RawCall::Getpgid)?;
        Linux.getpgid(pid)
    }
    fn getpgrp(&self) -> Pgid {
        self.saw(RawCall::Getpgrp);
        Linux.getpgrp()
    }
    fn setpgid(&self, pid: Pid, pgid: Pgid) -> io::Result<()> {
        self.saw(RawCall::Setpgid);
        self.fault(RawCall::Setpgid)?;
        Linux.setpgid(pid, pgid)
    }
    fn pidfd_open(&self, pid: Pid) -> io::Result<OwnedFd> {
        self.saw(RawCall::PidfdOpen);
        self.fault(RawCall::PidfdOpen)?;
        Linux.pidfd_open(pid)
    }
    fn pidfd_open_thread(&self, tid: Tid) -> io::Result<OwnedFd> {
        self.saw(RawCall::PidfdOpenThread);
        self.fault(RawCall::PidfdOpenThread)?;
        Linux.pidfd_open_thread(tid)
    }
    fn sched_yield(&self) {
        self.saw(RawCall::SchedYield);
        Linux.sched_yield();
    }
    fn kill(&self, pid: Pid, signal: Signal) -> io::Result<()> {
        self.saw(RawCall::Kill);
        self.fault(RawCall::Kill)?;
        Linux.kill(pid, signal)
    }
    fn prctl(&self, option: Prctl) -> io::Result<i32> {
        self.saw(RawCall::Prctl);
        self.fault(RawCall::Prctl)?;
        Linux.prctl(option)
    }
    fn pthread_self(&self) -> Pthread {
        self.saw(RawCall::PthreadSelf);
        Linux.pthread_self()
    }
    fn pthread_getattr_np(&self) -> io::Result<ThreadStack> {
        self.saw(RawCall::PthreadGetattrNp);
        self.fault(RawCall::PthreadGetattrNp)?;
        Linux.pthread_getattr_np()
    }
    unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, top: NonNull<u8>, arg: *mut c_void, flags: CloneVm) -> io::Result<Pid> {
        self.saw(RawCall::CloneVm);
        self.fault(RawCall::CloneVm)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.clone_vm(body, top, arg, flags) }
    }
    fn wait4(&self, pid: Pid) -> io::Result<Option<ExitStatus>> {
        self.saw(RawCall::Wait4);
        self.fault(RawCall::Wait4)?;
        Linux.wait4(pid)
    }
    fn pidfd_spawn(&self, plan: &SpawnPlan<'_>) -> io::Result<OwnedFd> {
        self.saw(RawCall::PidfdSpawn);
        self.fault(RawCall::PidfdSpawn)?;
        Linux.pidfd_spawn(plan)
    }
    fn pidfd_getpid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Pid> {
        self.saw(RawCall::PidfdGetpid);
        self.fault(RawCall::PidfdGetpid)?;
        Linux.pidfd_getpid(pidfd)
    }
    fn pipe2(&self) -> io::Result<(OwnedFd, OwnedFd)> {
        self.saw(RawCall::Pipe2);
        self.fault(RawCall::Pipe2)?;
        Linux.pipe2()
    }
    fn waitid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
        self.saw(RawCall::Waitid);
        self.fault(RawCall::Waitid)?;
        Linux.waitid(pidfd)
    }
    fn pidfd_get_info(&self, pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
        self.saw(RawCall::PidfdGetInfo);
        self.fault(RawCall::PidfdGetInfo)?;
        Linux.pidfd_get_info(pidfd)
    }
    fn pidfd_send_signal(&self, pidfd: BorrowedFd<'_>, signal: Signal) -> io::Result<()> {
        self.saw(RawCall::PidfdSendSignal);
        self.fault(RawCall::PidfdSendSignal)?;
        Linux.pidfd_send_signal(pidfd, signal)
    }
    fn exit(&self, code: u8) -> ! {
        self.saw(RawCall::Exit);
        Linux.exit(code)
    }
    fn uname(&self) -> io::Result<Uname> {
        self.saw(RawCall::Uname);
        self.fault(RawCall::Uname)?;
        Linux.uname()
    }
    fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit> {
        self.saw(RawCall::Getrlimit);
        self.fault(RawCall::Getrlimit)?;
        Linux.getrlimit(resource)
    }
    fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()> {
        self.saw(RawCall::Setrlimit);
        self.fault(RawCall::Setrlimit)?;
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
        self.saw(RawCall::Capget);
        self.fault(RawCall::Capget)?;
        Linux.capget()
    }
    fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()> {
        self.saw(RawCall::SchedSetaffinity);
        self.fault(RawCall::SchedSetaffinity)?;
        Linux.sched_setaffinity(pid, set)
    }
    fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet> {
        self.saw(RawCall::SchedGetaffinity);
        self.fault(RawCall::SchedGetaffinity)?;
        Linux.sched_getaffinity(pid)
    }
    fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()> {
        self.saw(RawCall::SchedSetscheduler);
        self.fault(RawCall::SchedSetscheduler)?;
        Linux.sched_setscheduler(pid, policy, priority)
    }
    fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy> {
        self.saw(RawCall::SchedGetscheduler);
        self.fault(RawCall::SchedGetscheduler)?;
        Linux.sched_getscheduler(pid)
    }
    fn sched_getcpu(&self) -> io::Result<u32> {
        self.saw(RawCall::SchedGetcpu);
        self.fault(RawCall::SchedGetcpu)?;
        Linux.sched_getcpu()
    }
    fn setpriority(&self, pid: Pid, nice: i32) -> io::Result<()> {
        self.saw(RawCall::Setpriority);
        self.fault(RawCall::Setpriority)?;
        Linux.setpriority(pid, nice)
    }
    fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize> {
        self.saw(RawCall::Getrandom);
        self.fault(RawCall::Getrandom)?;
        Linux.getrandom(buf, flags)
    }
    unsafe fn iommufd_option(&self, iommufd: BorrowedFd<'_>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
        self.saw(RawCall::IommufdOption);
        self.fault(RawCall::IommufdOption)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_option(iommufd, option, object_id, set) }
    }
    unsafe fn iommufd_iova_ranges(&self, iommufd: BorrowedFd<'_>, ioas_id: u32) -> io::Result<IovaRanges> {
        self.saw(RawCall::IommufdIovaRanges);
        self.fault(RawCall::IommufdIovaRanges)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_iova_ranges(iommufd, ioas_id) }
    }
    unsafe fn iommufd_map(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, user_va: usize, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
        self.saw(RawCall::IommufdMap);
        self.fault(RawCall::IommufdMap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_map(iommufd, ioas_id, user_va, length, iova, flags) }
    }
    unsafe fn iommufd_unmap(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
        self.saw(RawCall::IommufdUnmap);
        self.fault(RawCall::IommufdUnmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_unmap(iommufd, ioas_id, iova, length) }
    }
    unsafe fn dfl_port_dma_map(&self, port: BorrowedFd<'_>, user_addr: usize, length: u64) -> io::Result<u64> {
        self.saw(RawCall::DflPortDmaMap);
        self.fault(RawCall::DflPortDmaMap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.dfl_port_dma_map(port, user_addr, length) }
    }
    unsafe fn dfl_port_dma_unmap(&self, port: BorrowedFd<'_>, iova: u64) -> io::Result<()> {
        self.saw(RawCall::DflPortDmaUnmap);
        self.fault(RawCall::DflPortDmaUnmap)?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.dfl_port_dma_unmap(port, iova) }
    }
    fn socket(&self, domain: SocketDomain, kind: SocketKind) -> io::Result<OwnedFd> {
        self.saw(RawCall::Socket);
        self.fault(RawCall::Socket)?;
        Linux.socket(domain, kind)
    }
    fn socketpair(&self, kind: SocketKind) -> io::Result<(OwnedFd, OwnedFd)> {
        self.saw(RawCall::Socketpair);
        self.fault(RawCall::Socketpair)?;
        Linux.socketpair(kind)
    }
    fn bind(&self, fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
        self.saw(RawCall::Bind);
        self.fault(RawCall::Bind)?;
        Linux.bind(fd, addr)
    }
    fn listen(&self, fd: BorrowedFd<'_>, backlog: u32) -> io::Result<()> {
        self.saw(RawCall::Listen);
        self.fault(RawCall::Listen)?;
        Linux.listen(fd, backlog)
    }
    fn accept4(&self, fd: BorrowedFd<'_>) -> io::Result<(OwnedFd, NetAddr)> {
        self.saw(RawCall::Accept4);
        self.fault(RawCall::Accept4)?;
        Linux.accept4(fd)
    }
    fn connect(&self, fd: BorrowedFd<'_>, addr: &NetAddr) -> io::Result<()> {
        self.saw(RawCall::Connect);
        self.fault(RawCall::Connect)?;
        Linux.connect(fd, addr)
    }
    fn sendto(&self, fd: BorrowedFd<'_>, buf: &[u8], to: Option<SocketAddr>) -> io::Result<usize> {
        self.saw(RawCall::Sendto);
        self.fault(RawCall::Sendto)?;
        Linux.sendto(fd, buf, to)
    }
    fn recvfrom(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<(usize, NetAddr)> {
        self.saw(RawCall::Recvfrom);
        self.fault(RawCall::Recvfrom)?;
        Linux.recvfrom(fd, buf)
    }
    fn sendmsg(&self, fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<usize> {
        self.saw(RawCall::Sendmsg);
        self.fault(RawCall::Sendmsg)?;
        Linux.sendmsg(fd, msg)
    }
    fn recvmsg(&self, fd: BorrowedFd<'_>, msg: &mut RecvMsg<'_>) -> io::Result<usize> {
        self.saw(RawCall::Recvmsg);
        self.fault(RawCall::Recvmsg)?;
        Linux.recvmsg(fd, msg)
    }
    fn sendmmsg(&self, fd: BorrowedFd<'_>, msgs: &[SendMsg<'_>]) -> io::Result<usize> {
        self.saw(RawCall::Sendmmsg);
        self.fault(RawCall::Sendmmsg)?;
        Linux.sendmmsg(fd, msgs)
    }
    fn recvmmsg(&self, fd: BorrowedFd<'_>, msgs: &mut [RecvMsg<'_>]) -> io::Result<usize> {
        self.saw(RawCall::Recvmmsg);
        self.fault(RawCall::Recvmmsg)?;
        Linux.recvmmsg(fd, msgs)
    }
    fn recv_errqueue(&self, fd: BorrowedFd<'_>) -> io::Result<TxStamp> {
        self.saw(RawCall::RecvErrqueue);
        self.fault(RawCall::RecvErrqueue)?;
        Linux.recv_errqueue(fd)
    }
    fn getaddrinfo_a(&self, lookup: &NameLookup) -> io::Result<()> {
        self.saw(RawCall::GetaddrinfoA);
        self.fault(RawCall::GetaddrinfoA)?;
        Linux.getaddrinfo_a(lookup)
    }
    fn gai_suspend(&self, lookup: &NameLookup, timeout: Duration) -> io::Result<()> {
        self.saw(RawCall::GaiSuspend);
        self.fault(RawCall::GaiSuspend)?;
        Linux.gai_suspend(lookup, timeout)
    }
    fn gai_cancel(&self, lookup: &NameLookup) -> io::Result<bool> {
        self.saw(RawCall::GaiCancel);
        self.fault(RawCall::GaiCancel)?;
        Linux.gai_cancel(lookup)
    }
    fn getifaddrs(&self) -> io::Result<Vec<Interface>> {
        self.saw(RawCall::Getifaddrs);
        self.fault(RawCall::Getifaddrs)?;
        Linux.getifaddrs()
    }
    fn if_nametoindex(&self, ifname: &str) -> io::Result<u32> {
        self.saw(RawCall::IfNametoindex);
        self.fault(RawCall::IfNametoindex)?;
        Linux.if_nametoindex(ifname)
    }
    fn rtnl_getlink(&self, ifname: &str) -> io::Result<Link> {
        self.saw(RawCall::RtnlGetlink);
        self.fault(RawCall::RtnlGetlink)?;
        Linux.rtnl_getlink(ifname)
    }
    fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<EthtoolDrvInfo> {
        self.saw(RawCall::EthtoolDrvinfo);
        self.fault(RawCall::EthtoolDrvinfo)?;
        Linux.ethtool_drvinfo(ifname)
    }
    fn ethtool_channels(&self, ifname: &str) -> io::Result<EthtoolChannels> {
        self.saw(RawCall::EthtoolChannels);
        self.fault(RawCall::EthtoolChannels)?;
        Linux.ethtool_channels(ifname)
    }
    fn ethtool_ringparam(&self, ifname: &str) -> io::Result<EthtoolRingParam> {
        self.saw(RawCall::EthtoolRingparam);
        self.fault(RawCall::EthtoolRingparam)?;
        Linux.ethtool_ringparam(ifname)
    }
    fn ethtool_ts_info(&self, ifname: &str) -> io::Result<EthtoolTsInfo> {
        self.saw(RawCall::EthtoolTsInfo);
        self.fault(RawCall::EthtoolTsInfo)?;
        Linux.ethtool_ts_info(ifname)
    }
    fn rdma_sys_get(&self) -> io::Result<RdmaSys> {
        self.saw(RawCall::RdmaSysGet);
        self.fault(RawCall::RdmaSysGet)?;
        Linux.rdma_sys_get()
    }
    fn rdma_dev_get(&self, rdma_dev: &str) -> io::Result<RdmaDev> {
        self.saw(RawCall::RdmaDevGet);
        self.fault(RawCall::RdmaDevGet)?;
        Linux.rdma_dev_get(rdma_dev)
    }
    fn dcb_get(&self, ifname: &str) -> io::Result<Dcb> {
        self.saw(RawCall::DcbGet);
        self.fault(RawCall::DcbGet)?;
        Linux.dcb_get(ifname)
    }
    fn phc_open(&self, index: u32) -> io::Result<OwnedFd> {
        self.saw(RawCall::PhcOpen);
        self.fault(RawCall::PhcOpen)?;
        Linux.phc_open(index)
    }
    fn phc_gettime(&self, fd: BorrowedFd<'_>) -> io::Result<PhcTime> {
        self.saw(RawCall::PhcGettime);
        self.fault(RawCall::PhcGettime)?;
        Linux.phc_gettime(fd)
    }
    unsafe fn phc_offset(&self, fd: BorrowedFd<'_>, samples: u8) -> io::Result<PhcOffset> {
        self.saw(RawCall::PhcOffset);
        self.fault(RawCall::PhcOffset)?;
        // SAFETY: the caller's contract, passed on.
        unsafe { Linux.phc_offset(fd, samples) }
    }
    fn epoll_create1(&self) -> io::Result<OwnedFd> {
        self.saw(RawCall::EpollCreate1);
        self.fault(RawCall::EpollCreate1)?;
        Linux.epoll_create1()
    }
    fn epoll_ctl(&self, epfd: BorrowedFd<'_>, op: EpollCtl, fd: BorrowedFd<'_>, events: u32, data: u64) -> io::Result<()> {
        self.saw(RawCall::EpollCtl);
        self.fault(RawCall::EpollCtl)?;
        Linux.epoll_ctl(epfd, op, fd, events, data)
    }
    fn getsockname(&self, fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
        self.saw(RawCall::Getsockname);
        self.fault(RawCall::Getsockname)?;
        Linux.getsockname(fd)
    }
    fn getpeername(&self, fd: BorrowedFd<'_>) -> io::Result<NetAddr> {
        self.saw(RawCall::Getpeername);
        self.fault(RawCall::Getpeername)?;
        Linux.getpeername(fd)
    }
    fn shutdown(&self, fd: BorrowedFd<'_>, how: Shutdown) -> io::Result<()> {
        self.saw(RawCall::Shutdown);
        self.fault(RawCall::Shutdown)?;
        Linux.shutdown(fd, how)
    }
    fn setsockopt(&self, fd: BorrowedFd<'_>, opt: SockOpt) -> io::Result<()> {
        self.saw(RawCall::Setsockopt);
        self.fault(RawCall::Setsockopt)?;
        Linux.setsockopt(fd, opt)
    }
    fn getsockopt(&self, fd: BorrowedFd<'_>, level: c_int, name: c_int, value: &mut [u8]) -> io::Result<usize> {
        self.saw(RawCall::Getsockopt);
        self.fault(RawCall::Getsockopt)?;
        Linux.getsockopt(fd, level, name, value)
    }
    fn send_fds(&self, socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
        self.saw(RawCall::SendFds);
        self.fault(RawCall::SendFds)?;
        Linux.send_fds(socket, fds, bytes)
    }
    fn recv_fds(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
        self.saw(RawCall::RecvFds);
        self.fault(RawCall::RecvFds)?;
        Linux.recv_fds(socket, buf, max_fds)
    }
    fn shm_open(&self, name: &CStr, create: bool) -> io::Result<OwnedFd> {
        self.saw(RawCall::ShmOpen);
        self.fault(RawCall::ShmOpen)?;
        Linux.shm_open(name, create)
    }
    fn shm_unlink(&self, name: &CStr) -> io::Result<()> {
        self.saw(RawCall::ShmUnlink);
        self.fault(RawCall::ShmUnlink)?;
        Linux.shm_unlink(name)
    }
    fn fstat(&self, fd: BorrowedFd<'_>) -> io::Result<Metadata> {
        self.saw(RawCall::Fstat);
        self.fault(RawCall::Fstat)?;
        Linux.fstat(fd)
    }
    fn fstatfs(&self, fd: BorrowedFd<'_>) -> io::Result<StatFs> {
        self.saw(RawCall::Fstatfs);
        self.fault(RawCall::Fstatfs)?;
        Linux.fstatfs(fd)
    }
    fn pread(&self, fd: BorrowedFd<'_>, buf: &mut [u8], at: u64) -> io::Result<usize> {
        self.saw(RawCall::Pread);
        self.fault(RawCall::Pread)?;
        Linux.pread(fd, buf, at)
    }
    fn pwrite(&self, fd: BorrowedFd<'_>, buf: &[u8], at: u64) -> io::Result<usize> {
        self.saw(RawCall::Pwrite);
        self.fault(RawCall::Pwrite)?;
        Linux.pwrite(fd, buf, at)
    }
    fn preadv2(&self, fd: BorrowedFd<'_>, bufs: &mut [IoSliceMut<'_>], at: Option<u64>, flags: RwFlags) -> io::Result<usize> {
        self.saw(RawCall::Preadv2);
        self.fault(RawCall::Preadv2)?;
        Linux.preadv2(fd, bufs, at, flags)
    }
    fn pwritev2(&self, fd: BorrowedFd<'_>, bufs: &[IoSlice<'_>], at: u64, flags: RwFlags) -> io::Result<usize> {
        self.saw(RawCall::Pwritev2);
        self.fault(RawCall::Pwritev2)?;
        Linux.pwritev2(fd, bufs, at, flags)
    }
    fn statx(&self, fd: BorrowedFd<'_>, mask: StatxMask) -> io::Result<Statx> {
        self.saw(RawCall::Statx);
        self.fault(RawCall::Statx)?;
        Linux.statx(fd, mask)
    }
    fn fallocate(&self, fd: BorrowedFd<'_>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()> {
        self.saw(RawCall::Fallocate);
        self.fault(RawCall::Fallocate)?;
        Linux.fallocate(fd, mode, at, len)
    }
    fn renameat2(&self, from_dir: BorrowedFd<'_>, from: &Path, to_dir: BorrowedFd<'_>, to: &Path, flags: RenameFlags) -> io::Result<()> {
        self.saw(RawCall::Renameat2);
        self.fault(RawCall::Renameat2)?;
        Linux.renameat2(from_dir, from, to_dir, to, flags)
    }
    fn ioctl_getflags(&self, fd: BorrowedFd<'_>) -> io::Result<FileFlags> {
        self.saw(RawCall::IoctlGetflags);
        self.fault(RawCall::IoctlGetflags)?;
        Linux.ioctl_getflags(fd)
    }
    fn ioctl_get_encryption_policy(&self, fd: BorrowedFd<'_>) -> io::Result<Option<EncryptionPolicy>> {
        self.saw(RawCall::IoctlGetEncryptionPolicy);
        self.fault(RawCall::IoctlGetEncryptionPolicy)?;
        Linux.ioctl_get_encryption_policy(fd)
    }
    fn ioctl_get_encryption_key_status(&self, fd: BorrowedFd<'_>, key: &EncryptionKey) -> io::Result<KeyStatus> {
        self.saw(RawCall::IoctlGetEncryptionKeyStatus);
        self.fault(RawCall::IoctlGetEncryptionKeyStatus)?;
        Linux.ioctl_get_encryption_key_status(fd, key)
    }
    fn utimensat(&self, fd: BorrowedFd<'_>, times: FileTimes) -> io::Result<()> {
        self.saw(RawCall::Utimensat);
        self.fault(RawCall::Utimensat)?;
        Linux.utimensat(fd, times)
    }
    fn sync_file_range(&self, fd: BorrowedFd<'_>, at: u64, len: u64, flags: SyncRangeFlags) -> io::Result<()> {
        self.saw(RawCall::SyncFileRange);
        self.fault(RawCall::SyncFileRange)?;
        Linux.sync_file_range(fd, at, len, flags)
    }
}
