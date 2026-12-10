//! The raw calls each typed call and each release makes, observed through a kernel that traces
//! every method, against the table `RAW_CALLS` publishes.

use core::{
    cell::RefCell,
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    num::NonZeroUsize,
    ops::Range,
    ptr::NonNull,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    os::fd::{BorrowedFd, OwnedFd},
    panic,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
};

use worldports::{
    CapSet, CloneVm, ClonedExit, ClonedPid, CpuSet, DrvInfo, GetrandomFlags, IoasMapFlags, IommuOption, IovaRanges, MapFlags, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, Metadata,
    MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, PageScan, PageScanReport, Pid, Prot, Pthread, Rlimit, RlimitResource, SchedPolicy, Signal, StatFs, ThreadMemPolicy, ThreadStack, Uname,
    WallClockId, WallTime,
};
use worldports_host::{Fcntl, Host, Kernel, Leaked, Linux, Prctl, RAW_CALLS, RawCalls, SiteObserver, TypedCall};

use crate::{
    alone,
    kernel::{NOT_KERNEL_CALLS, catalogue, every_call},
};

thread_local! {
    /// The typed calls under way on this thread, innermost last.
    static UNDER_WAY: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// Where a raw call made outside any typed call is filed: a resource's release.
const RELEASE: &str = "(release)";

/// Files each method called under the typed call under way on its thread (or [`RELEASE`]); with a
/// fault, refuses that method the first time that typed call makes it (with `EIO`, instead of
/// the call), and stops the run when the typed call ends.
#[derive(Clone, Default)]
struct Tracing {
    seen: Arc<Mutex<BTreeMap<&'static str, BTreeSet<&'static str>>>>,
    fault: Option<(&'static str, &'static str)>,
    fired: Arc<AtomicBool>,
}

/// The payload that ends a run once its fault's typed call has answered.
struct Stopped;

impl Tracing {
    fn failing(entry: &'static str, method: &'static str) -> Self {
        Self {
            fault: Some((entry, method)),
            ..Self::default()
        }
    }
    fn under_way() -> &'static str {
        UNDER_WAY.with_borrow(|u| u.last().copied()).unwrap_or(RELEASE)
    }
    fn saw(&self, method: &'static str) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).entry(Self::under_way()).or_default().insert(method);
    }
    fn fault(&self, method: &'static str) -> io::Result<()> {
        if self.fault == Some((Self::under_way(), method)) && !self.fired.swap(true, Relaxed) {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    }
    fn seen(&self) -> BTreeMap<&'static str, BTreeSet<&'static str>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl SiteObserver for Tracing {}
// SAFETY: every call is `Linux`'s, after it is filed, or refused with an `Err` instead of the call.
unsafe impl Kernel for Tracing {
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
        self.saw("leak");
    }
    fn hand_over(&self, _: BorrowedFd<'_>) -> io::Result<()> {
        self.saw("hand_over");
        Ok(())
    }
    unsafe fn mmap(&self, addr: Option<NonNull<u8>>, len: NonZeroUsize, prot: Prot, flags: MapFlags, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
        self.saw("mmap");
        self.fault("mmap")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.mmap(addr, len, prot, flags, fd, offset) }
    }
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        self.saw("munmap");
        self.fault("munmap")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.munmap(addr, len) }
    }
    unsafe fn mprotect(&self, addr: NonNull<u8>, len: usize, prot: Prot) -> io::Result<()> {
        self.saw("mprotect");
        self.fault("mprotect")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.mprotect(addr, len, prot) }
    }
    unsafe fn madvise(&self, addr: NonNull<u8>, len: usize, advice: c_int) -> io::Result<()> {
        self.saw("madvise");
        self.fault("madvise")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.madvise(addr, len, advice) }
    }
    unsafe fn process_madvise(&self, pidfd: BorrowedFd<'_>, ranges: &[(usize, usize)], advice: c_int) -> io::Result<usize> {
        self.saw("process_madvise");
        self.fault("process_madvise")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.process_madvise(pidfd, ranges, advice) }
    }
    fn msync(&self, addr: NonNull<u8>, len: usize, flags: MsyncFlags) -> io::Result<()> {
        self.saw("msync");
        self.fault("msync")?;
        Linux.msync(addr, len, flags)
    }
    fn mseal(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.saw("mseal");
        self.fault("mseal")?;
        Linux.mseal(addr, len)
    }
    fn mincore(&self, addr: NonNull<u8>, len: usize, out: &mut [u8]) -> io::Result<()> {
        self.saw("mincore");
        self.fault("mincore")?;
        Linux.mincore(addr, len, out)
    }
    fn mlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.saw("mlock");
        self.fault("mlock")?;
        Linux.mlock(addr, len)
    }
    fn mlock2(&self, addr: NonNull<u8>, len: usize, on_fault: bool) -> io::Result<()> {
        self.saw("mlock2");
        self.fault("mlock2")?;
        Linux.mlock2(addr, len, on_fault)
    }
    fn munlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        self.saw("munlock");
        self.fault("munlock")?;
        Linux.munlock(addr, len)
    }
    fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()> {
        self.saw("mlockall");
        self.fault("mlockall")?;
        Linux.mlockall(flags)
    }
    fn munlockall(&self) -> io::Result<()> {
        self.saw("munlockall");
        self.fault("munlockall")?;
        Linux.munlockall()
    }
    fn mbind(&self, addr: NonNull<u8>, len: usize, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()> {
        self.saw("mbind");
        self.fault("mbind")?;
        Linux.mbind(addr, len, policy, nodes, flags)
    }
    fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
        self.saw("set_mempolicy");
        self.fault("set_mempolicy")?;
        Linux.set_mempolicy(policy, flags, nodes)
    }
    fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy> {
        self.saw("get_mempolicy");
        self.fault("get_mempolicy")?;
        Linux.get_mempolicy()
    }
    fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()> {
        self.saw("move_pages");
        self.fault("move_pages")?;
        Linux.move_pages(pid, pages, nodes, status, flags)
    }
    fn pagemap_scan(&self, base: usize, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
        self.saw("pagemap_scan");
        self.fault("pagemap_scan")?;
        Linux.pagemap_scan(base, range, scan)
    }
    fn default_huge_page(&self) -> Option<usize> {
        self.saw("default_huge_page");
        Linux.default_huge_page()
    }
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
        self.saw("memfd_create");
        self.fault("memfd_create")?;
        Linux.memfd_create(name, flags)
    }
    fn memfd_secret(&self) -> io::Result<OwnedFd> {
        self.saw("memfd_secret");
        self.fault("memfd_secret")?;
        Linux.memfd_secret()
    }
    fn ftruncate(&self, fd: BorrowedFd<'_>, len: u64) -> io::Result<()> {
        self.saw("ftruncate");
        self.fault("ftruncate")?;
        Linux.ftruncate(fd, len)
    }
    fn fcntl(&self, fd: BorrowedFd<'_>, command: Fcntl) -> io::Result<i32> {
        self.saw("fcntl");
        self.fault("fcntl")?;
        Linux.fcntl(fd, command)
    }
    fn dup(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.saw("dup");
        self.fault("dup")?;
        Linux.dup(fd)
    }
    fn dup_cloexec(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.saw("dup_cloexec");
        self.fault("dup_cloexec")?;
        Linux.dup_cloexec(fd)
    }
    fn kcmp_file(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<Ordering> {
        self.saw("kcmp_file");
        self.fault("kcmp_file")?;
        Linux.kcmp_file(a, b)
    }
    fn close(&self, fd: OwnedFd) -> io::Result<()> {
        self.saw("close");
        self.fault("close")?;
        Linux.close(fd)
    }
    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        self.saw("clock_gettime");
        Linux.clock_gettime(clock)
    }
    fn getpid(&self) -> Pid {
        self.saw("getpid");
        Linux.getpid()
    }
    fn getppid(&self) -> Pid {
        self.saw("getppid");
        Linux.getppid()
    }
    fn gettid(&self) -> Pid {
        self.saw("gettid");
        Linux.gettid()
    }
    fn pidfd_open(&self, pid: Pid) -> io::Result<OwnedFd> {
        self.saw("pidfd_open");
        self.fault("pidfd_open")?;
        Linux.pidfd_open(pid)
    }
    fn kill(&self, pid: Pid, signal: Signal) -> io::Result<()> {
        self.saw("kill");
        self.fault("kill")?;
        Linux.kill(pid, signal)
    }
    fn prctl(&self, option: Prctl) -> io::Result<i32> {
        self.saw("prctl");
        self.fault("prctl")?;
        Linux.prctl(option)
    }
    fn pthread_self(&self) -> Pthread {
        self.saw("pthread_self");
        Linux.pthread_self()
    }
    fn pthread_getattr_np(&self) -> io::Result<ThreadStack> {
        self.saw("pthread_getattr_np");
        self.fault("pthread_getattr_np")?;
        Linux.pthread_getattr_np()
    }
    unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, top: NonNull<u8>, arg: *mut c_void, flags: CloneVm) -> io::Result<ClonedPid> {
        self.saw("clone_vm");
        self.fault("clone_vm")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.clone_vm(body, top, arg, flags) }
    }
    fn waitpid_wall(&self, pid: &ClonedPid) -> io::Result<ClonedExit> {
        self.saw("waitpid_wall");
        self.fault("waitpid_wall")?;
        Linux.waitpid_wall(pid)
    }
    fn uname(&self) -> io::Result<Uname> {
        self.saw("uname");
        self.fault("uname")?;
        Linux.uname()
    }
    fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit> {
        self.saw("getrlimit");
        self.fault("getrlimit")?;
        Linux.getrlimit(resource)
    }
    fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()> {
        self.saw("setrlimit");
        self.fault("setrlimit")?;
        Linux.setrlimit(resource, limit)
    }
    fn geteuid(&self) -> u32 {
        self.saw("geteuid");
        Linux.geteuid()
    }
    fn getuid(&self) -> u32 {
        self.saw("getuid");
        Linux.getuid()
    }
    fn capget(&self) -> io::Result<CapSet> {
        self.saw("capget");
        self.fault("capget")?;
        Linux.capget()
    }
    fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()> {
        self.saw("sched_setaffinity");
        self.fault("sched_setaffinity")?;
        Linux.sched_setaffinity(pid, set)
    }
    fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet> {
        self.saw("sched_getaffinity");
        self.fault("sched_getaffinity")?;
        Linux.sched_getaffinity(pid)
    }
    fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()> {
        self.saw("sched_setscheduler");
        self.fault("sched_setscheduler")?;
        Linux.sched_setscheduler(pid, policy, priority)
    }
    fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy> {
        self.saw("sched_getscheduler");
        self.fault("sched_getscheduler")?;
        Linux.sched_getscheduler(pid)
    }
    fn sched_getcpu(&self) -> io::Result<u32> {
        self.saw("sched_getcpu");
        self.fault("sched_getcpu")?;
        Linux.sched_getcpu()
    }
    fn setpriority(&self, pid: Pid, nice: i32) -> io::Result<()> {
        self.saw("setpriority");
        self.fault("setpriority")?;
        Linux.setpriority(pid, nice)
    }
    fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize> {
        self.saw("getrandom");
        self.fault("getrandom")?;
        Linux.getrandom(buf, flags)
    }
    fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<DrvInfo> {
        self.saw("ethtool_drvinfo");
        self.fault("ethtool_drvinfo")?;
        Linux.ethtool_drvinfo(ifname)
    }
    unsafe fn iommufd_option(&self, iommufd: BorrowedFd<'_>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
        self.saw("iommufd_option");
        self.fault("iommufd_option")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_option(iommufd, option, object_id, set) }
    }
    unsafe fn iommufd_iova_ranges(&self, iommufd: BorrowedFd<'_>, ioas_id: u32) -> io::Result<IovaRanges> {
        self.saw("iommufd_iova_ranges");
        self.fault("iommufd_iova_ranges")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_iova_ranges(iommufd, ioas_id) }
    }
    unsafe fn iommufd_map(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, user_va: usize, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
        self.saw("iommufd_map");
        self.fault("iommufd_map")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_map(iommufd, ioas_id, user_va, length, iova, flags) }
    }
    unsafe fn iommufd_unmap(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
        self.saw("iommufd_unmap");
        self.fault("iommufd_unmap")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.iommufd_unmap(iommufd, ioas_id, iova, length) }
    }
    unsafe fn dfl_port_dma_map(&self, port: BorrowedFd<'_>, user_addr: usize, length: u64) -> io::Result<u64> {
        self.saw("dfl_port_dma_map");
        self.fault("dfl_port_dma_map")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.dfl_port_dma_map(port, user_addr, length) }
    }
    unsafe fn dfl_port_dma_unmap(&self, port: BorrowedFd<'_>, iova: u64) -> io::Result<()> {
        self.saw("dfl_port_dma_unmap");
        self.fault("dfl_port_dma_unmap")?;
        // SAFETY: the caller's contract, passed on to `Linux`.
        unsafe { Linux.dfl_port_dma_unmap(port, iova) }
    }
    fn unix_pair(&self) -> io::Result<(OwnedFd, OwnedFd)> {
        self.saw("unix_pair");
        self.fault("unix_pair")?;
        Linux.unix_pair()
    }
    fn unix_bind(&self, path: &Path) -> io::Result<OwnedFd> {
        self.saw("unix_bind");
        self.fault("unix_bind")?;
        Linux.unix_bind(path)
    }
    fn unix_connect(&self, path: &Path) -> io::Result<OwnedFd> {
        self.saw("unix_connect");
        self.fault("unix_connect")?;
        Linux.unix_connect(path)
    }
    fn unix_accept(&self, listener: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.saw("unix_accept");
        self.fault("unix_accept")?;
        Linux.unix_accept(listener)
    }
    fn send_fds(&self, socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
        self.saw("send_fds");
        self.fault("send_fds")?;
        Linux.send_fds(socket, fds, bytes)
    }
    fn recv_fds(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
        self.saw("recv_fds");
        self.fault("recv_fds")?;
        Linux.recv_fds(socket, buf, max_fds)
    }
    fn shm_open(&self, name: &CStr, create: bool) -> io::Result<OwnedFd> {
        self.saw("shm_open");
        self.fault("shm_open")?;
        Linux.shm_open(name, create)
    }
    fn shm_unlink(&self, name: &CStr) -> io::Result<()> {
        self.saw("shm_unlink");
        self.fault("shm_unlink")?;
        Linux.shm_unlink(name)
    }
    fn fstat(&self, fd: BorrowedFd<'_>) -> io::Result<Metadata> {
        self.saw("fstat");
        self.fault("fstat")?;
        Linux.fstat(fd)
    }
    fn fstatfs(&self, fd: BorrowedFd<'_>) -> io::Result<StatFs> {
        self.saw("fstatfs");
        self.fault("fstatfs")?;
        Linux.fstatfs(fd)
    }
}

/// The call methods that answer an `io::Result`, which [`Tracing`] can refuse.
const FAILABLE: [&str; 60] = [
    "mmap",
    "munmap",
    "mprotect",
    "madvise",
    "process_madvise",
    "msync",
    "mseal",
    "mincore",
    "mlock",
    "mlock2",
    "munlock",
    "mlockall",
    "munlockall",
    "mbind",
    "set_mempolicy",
    "get_mempolicy",
    "move_pages",
    "pagemap_scan",
    "memfd_create",
    "memfd_secret",
    "ftruncate",
    "fcntl",
    "dup",
    "dup_cloexec",
    "kcmp_file",
    "close",
    "pidfd_open",
    "kill",
    "prctl",
    "pthread_getattr_np",
    "clone_vm",
    "waitpid_wall",
    "uname",
    "getrlimit",
    "setrlimit",
    "capget",
    "sched_setaffinity",
    "sched_getaffinity",
    "sched_setscheduler",
    "sched_getscheduler",
    "sched_getcpu",
    "setpriority",
    "getrandom",
    "ethtool_drvinfo",
    "iommufd_option",
    "iommufd_iova_ranges",
    "iommufd_map",
    "iommufd_unmap",
    "dfl_port_dma_map",
    "dfl_port_dma_unmap",
    "unix_pair",
    "unix_bind",
    "unix_connect",
    "unix_accept",
    "send_fds",
    "recv_fds",
    "shm_open",
    "shm_unlink",
    "fstat",
    "fstatfs",
];

/// Every call method of `Kernel`, each overridden by [`Tracing`].
const TRACED: [&str; 68] = [
    "mmap",
    "munmap",
    "mprotect",
    "madvise",
    "process_madvise",
    "msync",
    "mseal",
    "mincore",
    "mlock",
    "mlock2",
    "munlock",
    "mlockall",
    "munlockall",
    "mbind",
    "set_mempolicy",
    "get_mempolicy",
    "move_pages",
    "pagemap_scan",
    "default_huge_page",
    "memfd_create",
    "memfd_secret",
    "ftruncate",
    "fcntl",
    "dup",
    "dup_cloexec",
    "kcmp_file",
    "close",
    "clock_gettime",
    "getpid",
    "getppid",
    "gettid",
    "pidfd_open",
    "kill",
    "prctl",
    "pthread_self",
    "pthread_getattr_np",
    "clone_vm",
    "waitpid_wall",
    "uname",
    "getrlimit",
    "setrlimit",
    "geteuid",
    "getuid",
    "capget",
    "sched_setaffinity",
    "sched_getaffinity",
    "sched_setscheduler",
    "sched_getscheduler",
    "sched_getcpu",
    "setpriority",
    "getrandom",
    "ethtool_drvinfo",
    "iommufd_option",
    "iommufd_iova_ranges",
    "iommufd_map",
    "iommufd_unmap",
    "dfl_port_dma_map",
    "dfl_port_dma_unmap",
    "unix_pair",
    "unix_bind",
    "unix_connect",
    "unix_accept",
    "send_fds",
    "recv_fds",
    "shm_open",
    "shm_unlink",
    "fstat",
    "fstatfs",
];

/// The raw calls of a row that no test makes on this machine: a huge-page mapping's page size
/// for `mmap_anon_at`, and the huge-page memfd of `shm.create`.
const UNSEEN: [(&str, &str); 2] = [("os.mmap_anon_at", "default_huge_page"), ("shm.create", "memfd_create")];

/// Every raw call `Linux` is asked for under a typed call is in that call's row, every one asked
/// for outside a typed call is a release's, and every row's call is seen (but [`UNSEEN`]).
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_table_lists_every_raw_call_linux_is_asked_for() {
    let k = Tracing::default();
    let w = Host::with_kernel(k.clone());
    every_call(&w);
    let seen = k.seen();
    let releases: BTreeSet<&str> = RAW_CALLS.iter().filter(|r| !r.entry.contains('.')).flat_map(|r| r.calls.iter().copied()).collect();
    for (by, calls) in &seen {
        let allowed: BTreeSet<&str> = if *by == RELEASE {
            releases.clone()
        } else {
            RawCalls::of(by).unwrap_or_else(|| panic!("{by} has no row")).calls.iter().copied().collect()
        };
        let stray: Vec<_> = calls.difference(&allowed).collect();
        assert!(stray.is_empty(), "{by} made {stray:?}, not in its row");
    }
}

/// Runs [`every_call`] with `k` on a thread of its own (a fault's run ends in a panic, and the
/// thread-wide state a failed call leaves dies with the thread), then undoes the process-wide
/// state a failed call can leave set.
fn run(k: &Tracing) {
    let k = k.clone();
    let ended = thread::spawn(move || every_call(&Host::with_kernel(k))).join();
    if let Err(payload) = ended {
        assert!(payload.is::<Stopped>() || payload.downcast_ref::<String>().is_some() || payload.downcast_ref::<&str>().is_some());
    }
    let _ = Linux.munlockall();
    let _ = Linux.prctl(Prctl::SetThpDisable(false));
    let _ = Linux.prctl(Prctl::SetMemoryMerge(false));
}

/// Each typed call's error paths make only the calls of its row: for every method a row lists,
/// a run refuses that method the first time the typed call makes it, and the calls the typed
/// call made until it answered are checked against its row. With the plain run, every row's
/// call is then seen (but [`UNSEEN`]).
///
/// Runs only with its process to itself (see [`alone`]): a refused call can leave process-wide
/// state behind (a lock of all memory, a prctl), which the run undoes after, but not before a
/// sibling test sees it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_error_path_makes_only_the_calls_of_its_row() {
    if !alone() {
        return;
    }
    let plain = Tracing::default();
    run(&plain);
    let mut seen = plain.seen();
    let on_the_plain_path = seen.clone();
    let mut unreached = Vec::new();
    for row in RAW_CALLS.iter().filter(|r| r.entry.contains('.')) {
        for &method in row.calls {
            let k = Tracing::failing(row.entry, method);
            run(&k);
            if !k.fired.load(Relaxed) {
                unreached.push((row.entry, method));
                continue;
            }
            let made = k.seen().remove(row.entry).unwrap_or_default();
            let stray: Vec<_> = made.iter().filter(|c| !row.calls.contains(c)).collect();
            assert!(stray.is_empty(), "{} with {method} refused made {stray:?}, not in its row", row.entry);
            seen.entry(row.entry).or_default().extend(made);
        }
    }
    // A call made only once another has failed (`shm.create`'s `close`) is not refused itself.
    let failable_unreached: Vec<_> = unreached
        .iter()
        .filter(|p| !UNSEEN.contains(p) && FAILABLE.contains(&p.1) && on_the_plain_path.get(p.0).is_some_and(|m| m.contains(p.1)))
        .collect();
    assert!(failable_unreached.is_empty(), "never reached to refuse: {failable_unreached:?}");
    for row in RAW_CALLS.iter().filter(|r| r.entry.contains('.')) {
        let made = seen.get(row.entry);
        for call in row.calls {
            let was = made.is_some_and(|m| m.contains(call)) || UNSEEN.contains(&(row.entry, call));
            assert!(was, "{} lists {call}, never seen", row.entry);
        }
    }
}

/// The table has a row for every catalogue entry that reaches a kernel and none for one that
/// does not, and names only methods of `Kernel`; [`Tracing`] overrides every one.
#[test]
fn the_table_covers_the_catalogue_and_names_kernel_methods() {
    let rows: BTreeSet<&str> = RAW_CALLS.iter().map(|r| r.entry).collect();
    for e in catalogue() {
        assert_eq!(rows.contains(e), !NOT_KERNEL_CALLS.contains(&e), "{e}");
    }
    let source = include_str!("../../../../crates/worldports-host/src/kernel.rs");
    let methods: BTreeSet<&str> = source
        .lines()
        .skip_while(|l| !l.starts_with("pub unsafe trait Kernel"))
        .take_while(|l| *l != "}")
        .filter_map(|l| l.strip_prefix("    unsafe fn ").or_else(|| l.strip_prefix("    fn ")))
        .filter_map(|l| l.split('(').next())
        .collect();
    let hooks = ["enter", "leave", "leak", "hand_over", "for_worker"];
    let calls: BTreeSet<&str> = methods.iter().copied().filter(|m| !hooks.contains(m)).collect();
    assert_eq!(calls, TRACED.into_iter().collect(), "`Tracing` overrides every call method");
    for row in RAW_CALLS {
        for call in row.calls {
            assert!(methods.contains(call), "{}: {call} is no method of `Kernel`", row.entry);
        }
    }
}
