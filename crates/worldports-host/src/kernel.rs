//! `Kernel`: the system calls `Host`'s parts are built on, as a trait a test or a simulator can
//! substitute; `Linux`, the running kernel; and the running kernel's version, read once.

mod files;
mod hooks;
mod linux;
mod raw_calls;
mod running;

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    num::NonZeroUsize,
    ops::Range,
    ptr::NonNull,
};
use std::{
    io,
    os::fd::{BorrowedFd, OwnedFd},
    path::Path,
    vec::Vec,
};

use worldports::{
    CapSet, CloneVm, ClonedExit, ClonedPid, CpuSet, DrvInfo, GetrandomFlags, IoasMapFlags, IommuOption, IovaRanges, MapFlags, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, Metadata,
    MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, PageScan, PageScanReport, Pid, Prot, Pthread, Rlimit, RlimitResource, SchedPolicy, Signal, StatFs, ThreadMemPolicy, ThreadStack, Uname,
    WallClockId, WallTime,
};

pub use self::hooks::{Leaked, SiteObserver, TypedCall};
pub use self::linux::Linux;
pub(crate) use self::linux::timespec;
pub use self::raw_calls::{RAW_CALLS, RawCalls};
pub use self::running::running_kernel;
pub(crate) use self::running::{backstop, checked_on};
use crate::linux::{fs as raw_fs, os as raw, shm as raw_shm};
pub use crate::linux::{fs::OfdCommand, os::Fcntl, os::Prctl};

/// The `EINVAL` of a range that passes the top of the address space.
fn wraps(addr: NonNull<u8>, len: usize) -> io::Result<()> {
    addr.addr().get().checked_add(len).map(drop).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))
}

/// The system calls `Host`'s typed parts ([`LibcOs`](crate::LibcOs),
/// [`PosixShm`](struct@crate::PosixShm)) are built on: one method per call, named after it.
///
/// **Two levels to substitute at.** A world that implements `World` itself controls everything.
/// A `Kernel` keeps `Host`'s typed logic (range checks, `GivenBack`, descriptor conversion,
/// rounding to whole pages) and replaces only the calls under it: a test that needs "the third
/// `munmap` fails with `ENOMEM`" wraps [`Linux`] in a few lines and keeps every real code path
/// above it.
///
/// **Every method has a default: the real call.** [`Linux`] is the trait with nothing
/// overridden. A wrapper overrides the calls it changes and inherits the real system for the
/// rest, so a call it forgets to override reaches the real kernel.
///
/// **The typed call announces itself.** Each method of the typed parts calls
/// [`enter`](Self::enter) with its catalogue entry (`os.munmap`) before its first raw call, and
/// [`leave`](Self::leave) after its last, so a fault fires by the typed call, whatever raw calls it
/// makes. An `Err` from `enter` is returned by the typed call through its own error convention
/// (a `GivenBack` gives the resource back), and the call has no effect. The waits
/// (`futex_wait`, `futex_wake`, `poll`, the spins), the fork guard and the workers are not
/// kernel calls of this trait: a simulator models them in its own `Os`.
///
/// **Signatures.** Descriptors are `BorrowedFd`/`OwnedFd`, buffers are slices, flags are the
/// contract's flag types, and the lengths of `mmap` and `munmap` are `NonZeroUsize`. A method is
/// `unsafe` only where the call itself can invalidate memory the program uses (`mmap`, `munmap`,
/// `mprotect`, `madvise`, `process_madvise`, `clone_vm`) or hand it to a device (the DMA calls).
/// The typed parts check every count a method returns against the buffer they passed
/// (`n <= buf.len()`) and panic, naming the call, on one that does not fit: a wrong
/// implementation is a bug, not an errno.
///
/// Every method is `#[track_caller]`, so a fault a wrapper fires names the program's line. A
/// resource's `Drop` cannot carry it, so the `munmap` and `close` of a drop name this crate's line.
///
/// **What each typed call makes.** A typed call may make more raw calls than the one it is
/// named after, and a resource's drop releases it through `munmap`/`close` with no `enter`:
/// [`RAW_CALLS`] lists, for every catalogue entry and every release, the methods it may call,
/// so a simulator can check it overrides each one it must.
///
/// A body that panics (a count beyond its buffer) unwinds past `leave`: a simulator that catches
/// the panic sees one `enter` more than `leave`s.
///
/// # Safety
///
/// `Host`'s typed parts turn this kernel's answers into owned resources (a mapping, a region, a
/// descriptor) that safe code then reads, writes and releases, so an implementation must answer
/// as Linux does wherever an answer is trusted. The typed parts' safety comments cite these
/// promises by name:
///
/// - **Mapped:** `mmap` answering `Ok(p)` has mapped `[p, p + len)` with the protection, flags,
///   file and offset asked for, at `addr` when the flags hold `MAP_FIXED` or
///   `MAP_FIXED_NOREPLACE`, and nothing else owns the run.
/// - **In range:** the calls that take a range (`mmap` with `MAP_FIXED`, `munmap`, `mprotect`,
///   `madvise`, `process_madvise`, `msync`, `mseal`, `mlock`, `mlock2`, `munlock`, `mbind`, the
///   DMA calls) act on that range only, and `munmap` answering `Ok` leaves no mapping of it.
/// - **No effect on `Err`,** for `munmap` and `MAP_FIXED` `mmap` only: `munmap` answering `Err`
///   unmapped nothing (so a mapping given back on its refusal is still whole), and an `mmap`
///   with `MAP_FIXED` answering `Err` touched nothing outside `[addr, addr + len)`. Linux keeps
///   this: a split it cannot make leaves the range mapped. The other range calls (`mprotect`,
///   `madvise`, `mlock`, `mbind`, …) may have applied to part of their range when they answer
///   `Err`, as Linux's do over several mappings or a hole; the typed parts rely on no answer of
///   theirs, so a fault model may apply part of one and then fail it.
/// - **Own descriptors:** every `OwnedFd` answered (`memfd_create`, `memfd_secret`, `dup`,
///   `dup_cloexec`, `pidfd_open`, the `unix_*` calls, `recv_fds`, `shm_open`) is a descriptor
///   nothing else owns, and `close` closes only the descriptor it is given.
/// - **True facts:** `fstat` and `fstatfs` describe the descriptor they are given (a region is
///   mapped at `fstat`'s size; a hugetlbfs file's page is `fstatfs`'s block size), `ftruncate`
///   sets the size it is given, and `default_huge_page` is the size a `MAP_HUGETLB` mapping is
///   made in.
/// - **As Linux:** `clone_vm` and `waitpid_wall` behave as Linux's.
///
/// An implementation that forwards each call to [`Linux`] (or to the method's default), and
/// refuses with an `Err` instead of making the call, keeps all of these: a refusal has no effect
/// to trust. Counts (`getrandom`, `send_fds`, `recv_fds`, `process_madvise`) need no promise:
/// the typed parts check them.
///
/// **A fault after the effect.** A crash model's "the unmap happened, and the answer was lost"
/// must not answer `Err` after making the call: the typed call would give back a mapping that
/// is gone, and its drop would unmap the range again, perhaps another owner's by then. It
/// answers `Ok` and records the fault for the model (a later call, or the restart, sees it), or
/// it ends the process at that point, as a crash does.
///
/// # Errors
///
/// Each call's errors are those of the Linux call it is named after.
///
/// ```
/// use std::{
///     io,
///     sync::{Arc, atomic::{AtomicU32, Ordering}},
/// };
///
/// use worldports::{GivenBack, MapFlags, Prot, prelude::*};
/// use worldports_host::{TypedCall, Host, Kernel, SiteObserver, SystemClock};
///
/// /// Refuses the second `os.munmap` with `ENOMEM`.
/// #[derive(Clone, Default)]
/// struct SecondUnmapFails(Arc<AtomicU32>);
///
/// impl SiteObserver for SecondUnmapFails {}
/// // SAFETY: every call is the real one; `enter` only refuses.
/// unsafe impl Kernel for SecondUnmapFails {
///     fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
///         if call.entry() == "os.munmap" && self.0.fetch_add(1, Ordering::Relaxed) == 1 {
///             return Err(io::Error::from_raw_os_error(libc::ENOMEM));
///         }
///         Ok(())
///     }
/// }
///
/// let w: Host<SystemClock, SecondUnmapFails> = Host::with_kernel(SecondUnmapFails::default());
/// let map = w.os().mmap_anon(8192, Prot::READ | Prot::WRITE, MapFlags::PRIVATE)?;
/// let kept = w.os().munmap(map, 0..4096).map_err(|(e, _)| e)?.tail.expect("the second page");
/// let (e, back) = w.os().munmap(kept, 0..4096).unwrap_err();
/// assert_eq!(e.raw_os_error(), Some(libc::ENOMEM)); // refused, with no effect:
/// assert_eq!(back.len(), 4096); // the page is given back, still mapped
/// # Ok::<(), io::Error>(())
/// ```
#[expect(clippy::missing_errors_doc, reason = "each call's errors are the Linux call's, stated once above")]
pub unsafe trait Kernel: SiteObserver + Clone + Send + Sync + 'static {
    /// Called by a typed call before its first raw call. An `Err` is that call's answer, and the
    /// call has no effect. [`Linux`]: nothing.
    ///
    /// # Errors
    ///
    /// The error the typed call returns.
    #[inline(always)]
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        let _ = call;
        Ok(())
    }
    /// Called by a typed call after its last raw call, with its outcome. It is not called when
    /// `enter` refused the call. [`Linux`]: nothing.
    #[inline(always)]
    #[track_caller]
    fn leave(&self, call: &TypedCall<'_>, outcome: Result<(), &io::Error>) {
        let _ = (call, outcome);
    }
    /// Called when a resource made over this kernel is kept for the rest of the process
    /// (`Leak::leak`), before it is forgotten. [`Linux`]: nothing.
    #[inline(always)]
    #[track_caller]
    fn leak(&self, resource: Leaked<'_>) {
        let _ = resource;
    }
    /// Called before a descriptor made over this kernel leaves the world as an `OwnedFd`
    /// (`IntoOwnedFd`). An `Err` refuses, and the resource is given back. [`Linux`]: `Ok`.
    ///
    /// # Errors
    ///
    /// The refusal.
    #[inline(always)]
    #[track_caller]
    fn hand_over(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        let _ = fd;
        Ok(())
    }
    /// Returns the kernel a worker process uses, made from nothing: `Some` only for a kernel with
    /// no state, which a worker forked by the fork server can rebuild. With the default, `None`,
    /// `fork_worker` answers `Unavailable`. [`Linux`]: `Some(Linux)`.
    #[inline(always)]
    #[must_use]
    fn for_worker() -> Option<Self> {
        None
    }

    /// `mmap(2)` at the hint `addr` (or where the kernel picks), returning the run's address.
    ///
    /// # Safety
    ///
    /// When `flags` holds `MAP_FIXED`, `[addr, addr + len)` is a run the caller owns and no Rust
    /// reference points into it: the new mapping replaces whatever was there.
    #[inline]
    #[track_caller]
    unsafe fn mmap(&self, addr: Option<NonNull<u8>>, len: NonZeroUsize, prot: Prot, flags: MapFlags, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
        // SAFETY: the caller's contract (this fn's `# Safety`), which is `raw::mmap`'s.
        unsafe { raw::mmap(addr.map_or(0, |a| a.addr().get()), len.get(), prot.bits(), flags.bits(), fd, offset) }
    }
    /// `munmap(2)`.
    ///
    /// # Safety
    ///
    /// `[addr, addr + len)` lies in a run the caller owns, and no Rust reference points into it.
    #[inline]
    #[track_caller]
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        // SAFETY: the caller's contract, which is `raw::munmap`'s.
        unsafe { raw::munmap(addr.as_ptr(), len.get()) }
    }
    /// `mprotect(2)`.
    ///
    /// # Safety
    ///
    /// As [`munmap`](Self::munmap): a protection change may fault code that reads the range.
    #[inline]
    #[track_caller]
    unsafe fn mprotect(&self, addr: NonNull<u8>, len: usize, prot: Prot) -> io::Result<()> {
        // SAFETY: the caller's contract, which is `raw::mprotect`'s.
        unsafe { raw::mprotect(addr.as_ptr(), len, prot.bits()) }
    }
    /// `madvise(2)` with the advice's value (`MADV_*`).
    ///
    /// # Safety
    ///
    /// As [`munmap`](Self::munmap): an advice may drop the pages' contents.
    #[inline]
    #[track_caller]
    unsafe fn madvise(&self, addr: NonNull<u8>, len: usize, advice: c_int) -> io::Result<()> {
        // SAFETY: the caller's contract, which is `raw::madvise`'s.
        unsafe { raw::madvise(addr.as_ptr(), len, advice) }
    }
    /// `process_madvise(2)` of `ranges` (address, length) of the process `pidfd` names.
    ///
    /// # Safety
    ///
    /// When `advice` discards contents and `pidfd` names this process, no Rust reference points
    /// into `ranges` and no memory Rust manages lies in them.
    #[inline]
    #[track_caller]
    unsafe fn process_madvise(&self, pidfd: BorrowedFd<'_>, ranges: &[(usize, usize)], advice: c_int) -> io::Result<usize> {
        // SAFETY: the caller's contract, which is `raw::process_madvise`'s.
        unsafe { raw::process_madvise(pidfd, ranges, advice) }
    }
    /// `msync(2)`. It writes the pages back and changes none.
    #[inline]
    #[track_caller]
    fn msync(&self, addr: NonNull<u8>, len: usize, flags: MsyncFlags) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: a range that does not wrap; `msync` reads the pages and changes no byte of them.
        unsafe { raw::msync(addr.as_ptr(), len, flags.bits()) }
    }
    /// `mseal(2)`. Sealing forbids later changes to the mappings; it changes no byte.
    #[inline]
    #[track_caller]
    fn mseal(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: a range that does not wrap; sealing changes no byte and moves no page.
        unsafe { raw::mseal(addr.as_ptr(), len) }
    }
    /// `mincore(2)`, one byte per page into `out`.
    #[inline]
    #[track_caller]
    fn mincore(&self, addr: NonNull<u8>, len: usize, out: &mut [u8]) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: a range that does not wrap (checked above), which is all `raw::mincore` asks.
        unsafe { raw::mincore(addr.as_ptr(), len, out) }
    }
    /// `mlock(2)`.
    #[inline]
    #[track_caller]
    fn mlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: a range that does not wrap (checked above), which is all `raw::mlock` asks.
        unsafe { raw::mlock(addr.as_ptr(), len) }
    }
    /// `mlock2(2)`, with `MLOCK_ONFAULT` when `on_fault`.
    #[inline]
    #[track_caller]
    fn mlock2(&self, addr: NonNull<u8>, len: usize, on_fault: bool) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: as `mlock`.
        unsafe { raw::mlock2(addr.as_ptr(), len, on_fault) }
    }
    /// `munlock(2)`.
    #[inline]
    #[track_caller]
    fn munlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: as `mlock`.
        unsafe { raw::munlock(addr.as_ptr(), len) }
    }
    /// `mlockall(2)`.
    #[inline]
    #[track_caller]
    fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()> {
        raw::mlockall(flags.bits())
    }
    /// `munlockall(2)`.
    #[inline]
    #[track_caller]
    fn munlockall(&self) -> io::Result<()> {
        raw::munlockall()
    }
    /// `mbind(2)`. Moving pages keeps their contents.
    #[inline]
    #[track_caller]
    fn mbind(&self, addr: NonNull<u8>, len: usize, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()> {
        wraps(addr, len)?;
        // SAFETY: a range that does not wrap; a policy and a move change where pages live, never
        // what they hold.
        unsafe { raw::mbind(addr.as_ptr(), len, policy, nodes, flags.bits()) }
    }
    /// `set_mempolicy(2)`.
    #[inline]
    #[track_caller]
    fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
        raw::set_mempolicy(policy, flags, nodes)
    }
    /// `get_mempolicy(2)` of the calling thread.
    #[inline]
    #[track_caller]
    fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy> {
        raw::get_mempolicy()
    }
    /// `move_pages(2)` of process `pid` (`None`: the caller).
    #[inline]
    #[track_caller]
    fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()> {
        raw::move_pages(pid.map_or(0, Pid::raw), pages, nodes, status, flags.bits())
    }
    /// `ioctl(PAGEMAP_SCAN)` over `range` of the run at `base`, read-only, on this process's
    /// `/proc/self/pagemap`.
    #[inline]
    #[track_caller]
    fn pagemap_scan(&self, base: usize, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
        raw::pagemap_scan(base, range, scan)
    }
    /// The size of the huge pages `MAP_HUGETLB` maps when it names none: `Hugepagesize` of
    /// `/proc/meminfo`, read once per process; `None` without huge pages. Not a system call: the
    /// one fact of the machine `mmap_anon` needs to round a huge mapping to whole pages.
    #[inline]
    #[track_caller]
    fn default_huge_page(&self) -> Option<usize> {
        raw::default_huge_page()
    }

    /// `memfd_create(2)`.
    #[inline]
    #[track_caller]
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
        raw::memfd_create(name, flags.bits())
    }
    /// `memfd_secret(2)`, close-on-exec.
    #[inline]
    #[track_caller]
    fn memfd_secret(&self) -> io::Result<OwnedFd> {
        raw::memfd_secret()
    }
    /// `ftruncate(2)`.
    #[inline]
    #[track_caller]
    fn ftruncate(&self, fd: BorrowedFd<'_>, len: u64) -> io::Result<()> {
        raw::ftruncate(fd, len)
    }
    /// `fcntl(2)` with an integer command: the flags and the seals.
    #[inline]
    #[track_caller]
    fn fcntl(&self, fd: BorrowedFd<'_>, command: Fcntl) -> io::Result<i32> {
        raw::fcntl(fd, command)
    }
    /// `dup(2)`.
    #[inline]
    #[track_caller]
    fn dup(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        raw::dup(fd)
    }
    /// `fcntl(2)` `F_DUPFD_CLOEXEC`.
    #[inline]
    #[track_caller]
    fn dup_cloexec(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        raw::dup_cloexec(fd)
    }
    /// `kcmp(2)` `KCMP_FILE` of two descriptors of this process.
    #[inline]
    #[track_caller]
    fn kcmp_file(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<Ordering> {
        raw::kcmp_file(a, b)
    }
    /// `close(2)`, its answer seen. The descriptor is released whatever it answers.
    #[inline]
    #[track_caller]
    fn close(&self, fd: OwnedFd) -> io::Result<()> {
        raw::close(fd)
    }

    /// `clock_gettime(2)` of a wall clock, through the vDSO.
    #[inline]
    #[track_caller]
    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        raw::clock_gettime(clock)
    }
    /// `getpid(2)`.
    #[inline]
    #[track_caller]
    fn getpid(&self) -> Pid {
        Pid::from_raw(raw::getpid()).unwrap_or(Pid::INIT)
    }
    /// `getppid(2)`.
    #[inline]
    #[track_caller]
    fn getppid(&self) -> Pid {
        Pid::from_raw(raw::getppid()).unwrap_or(Pid::INIT)
    }
    /// `gettid(2)`.
    #[inline]
    #[track_caller]
    fn gettid(&self) -> Pid {
        Pid::from_raw(raw::gettid()).unwrap_or(Pid::INIT)
    }
    /// `pidfd_open(2)`.
    #[inline]
    #[track_caller]
    fn pidfd_open(&self, pid: Pid) -> io::Result<OwnedFd> {
        raw::pidfd_open(pid.raw())
    }
    /// `kill(2)`.
    #[inline]
    #[track_caller]
    fn kill(&self, pid: Pid, signal: Signal) -> io::Result<()> {
        raw::kill(pid.raw(), signal)
    }
    /// `prctl(2)` with an integer option.
    #[inline]
    #[track_caller]
    fn prctl(&self, option: Prctl) -> io::Result<i32> {
        raw::prctl(option)
    }
    /// `pthread_self(3)`: the C library's handle of the calling thread.
    #[inline]
    #[track_caller]
    fn pthread_self(&self) -> Pthread {
        raw::pthread_self()
    }
    /// `pthread_getattr_np(3)`: the calling thread's stack.
    #[inline]
    #[track_caller]
    fn pthread_getattr_np(&self) -> io::Result<ThreadStack> {
        raw::thread_stack()
    }
    /// `clone(2)` with `CLONE_VM` of `body(arg)` on the stack whose top is `top`.
    ///
    /// # Safety
    ///
    /// As `Os::clone_vm`: `top` is the end of a writable run the caller owns and no one else uses
    /// until the helper has been waited for, and `body` is sound to run there on `arg`.
    #[inline]
    #[track_caller]
    unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, top: NonNull<u8>, arg: *mut c_void, flags: CloneVm) -> io::Result<ClonedPid> {
        // SAFETY: the caller's contract, which is `raw::clone_vm`'s.
        unsafe { raw::clone_vm(body, top.as_ptr(), arg, flags) }
    }
    /// `waitpid(2)` with `__WALL` of a `clone_vm` helper, retried on `EINTR`.
    #[inline]
    #[track_caller]
    fn waitpid_wall(&self, pid: &ClonedPid) -> io::Result<ClonedExit> {
        raw::waitpid_wall(pid)
    }

    /// `uname(2)`.
    #[inline]
    #[track_caller]
    fn uname(&self) -> io::Result<Uname> {
        raw::uname()
    }
    /// `getrlimit(2)`.
    #[inline]
    #[track_caller]
    fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit> {
        raw::getrlimit(resource)
    }
    /// `setrlimit(2)`.
    #[inline]
    #[track_caller]
    fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()> {
        raw::setrlimit(resource, limit)
    }
    /// `geteuid(2)`.
    #[inline]
    #[track_caller]
    fn geteuid(&self) -> u32 {
        raw::geteuid()
    }
    /// `getuid(2)`.
    #[inline]
    #[track_caller]
    fn getuid(&self) -> u32 {
        raw::getuid()
    }
    /// `capget(2)`: the calling thread's effective set.
    #[inline]
    #[track_caller]
    fn capget(&self) -> io::Result<CapSet> {
        raw::capget()
    }
    /// `sched_setaffinity(2)` of `pid` (`None`: the caller).
    #[inline]
    #[track_caller]
    fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()> {
        raw::sched_setaffinity(pid.map_or(0, Pid::raw), set)
    }
    /// `sched_getaffinity(2)` of `pid` (`None`: the caller).
    #[inline]
    #[track_caller]
    fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet> {
        raw::sched_getaffinity(pid.map_or(0, Pid::raw))
    }
    /// `sched_setscheduler(2)` of `pid` (`None`: the caller).
    #[inline]
    #[track_caller]
    fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()> {
        raw::sched_setscheduler(pid.map_or(0, Pid::raw), policy, priority)
    }
    /// `sched_getscheduler(2)` of `pid` (`None`: the caller).
    #[inline]
    #[track_caller]
    fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy> {
        raw::sched_getscheduler(pid.map_or(0, Pid::raw))
    }
    /// `sched_getcpu(3)`.
    #[inline]
    #[track_caller]
    fn sched_getcpu(&self) -> io::Result<u32> {
        raw::sched_getcpu()
    }
    /// `setpriority(2)` `PRIO_PROCESS` of one process or thread.
    #[inline]
    #[track_caller]
    fn setpriority(&self, pid: Pid, nice: i32) -> io::Result<()> {
        raw::setpriority(pid.raw(), nice)
    }
    /// `getrandom(2)`: the bytes written into `buf`.
    #[inline]
    #[track_caller]
    fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize> {
        raw::getrandom(buf, flags.bits())
    }
    /// `ioctl(SIOCETHTOOL, ETHTOOL_GDRVINFO)` on network interface `ifname`, through a socket
    /// of its own (`socket(2)` then `ioctl(2)`).
    #[inline]
    #[track_caller]
    fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<DrvInfo> {
        raw::ethtool_drvinfo(ifname)
    }

    /// `ioctl(IOMMU_OPTION)`.
    ///
    /// # Safety
    ///
    /// `iommufd` is a `/dev/iommu` descriptor: another device would read the request as its own.
    #[inline]
    #[track_caller]
    unsafe fn iommufd_option(&self, iommufd: BorrowedFd<'_>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
        // SAFETY: the caller's contract, which is `raw::iommufd_option`'s.
        unsafe { raw::iommufd_option(iommufd, option, object_id, set) }
    }
    /// `ioctl(IOMMU_IOAS_IOVA_RANGES)`.
    ///
    /// # Safety
    ///
    /// As [`iommufd_option`](Self::iommufd_option).
    #[inline]
    #[track_caller]
    unsafe fn iommufd_iova_ranges(&self, iommufd: BorrowedFd<'_>, ioas_id: u32) -> io::Result<IovaRanges> {
        // SAFETY: the caller's contract, which is `raw::iommufd_iova_ranges`'s.
        unsafe { raw::iommufd_iova_ranges(iommufd, ioas_id) }
    }
    /// `ioctl(IOMMU_IOAS_MAP)` of `[user_va, user_va + length)` at `iova`.
    ///
    /// # Safety
    ///
    /// As [`iommufd_option`](Self::iommufd_option), and the device's access to the range is the
    /// caller's to keep apart from Rust references.
    #[inline]
    #[track_caller]
    unsafe fn iommufd_map(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, user_va: usize, length: u64, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
        // SAFETY: the caller's contract, which is `raw::iommufd_map`'s.
        unsafe { raw::iommufd_map(iommufd, ioas_id, user_va, length, iova, flags) }
    }
    /// `ioctl(IOMMU_IOAS_UNMAP)`.
    ///
    /// # Safety
    ///
    /// As [`iommufd_option`](Self::iommufd_option).
    #[inline]
    #[track_caller]
    unsafe fn iommufd_unmap(&self, iommufd: BorrowedFd<'_>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
        // SAFETY: the caller's contract, which is `raw::iommufd_unmap`'s.
        unsafe { raw::iommufd_unmap(iommufd, ioas_id, iova, length) }
    }
    /// `ioctl(DFL_FPGA_PORT_DMA_MAP)` of `[user_addr, user_addr + length)`.
    ///
    /// # Safety
    ///
    /// `port` is a DFL port descriptor, and the accelerator's access to the range is the caller's
    /// to keep apart from Rust references.
    #[inline]
    #[track_caller]
    unsafe fn dfl_port_dma_map(&self, port: BorrowedFd<'_>, user_addr: usize, length: u64) -> io::Result<u64> {
        // SAFETY: the caller's contract, which is `raw::dfl_port_dma_map`'s.
        unsafe { raw::dfl_port_dma_map(port, user_addr, length) }
    }
    /// `ioctl(DFL_FPGA_PORT_DMA_UNMAP)`.
    ///
    /// # Safety
    ///
    /// `port` is a DFL port descriptor.
    #[inline]
    #[track_caller]
    unsafe fn dfl_port_dma_unmap(&self, port: BorrowedFd<'_>, iova: u64) -> io::Result<()> {
        // SAFETY: the caller's contract, which is `raw::dfl_port_dma_unmap`'s.
        unsafe { raw::dfl_port_dma_unmap(port, iova) }
    }

    /// `socketpair(AF_UNIX, SOCK_STREAM)`, close-on-exec.
    #[inline]
    #[track_caller]
    fn unix_pair(&self) -> io::Result<(OwnedFd, OwnedFd)> {
        raw::unix_pair()
    }
    /// `socket(2)` and `bind(2)` then `listen(2)` of a Unix stream socket at `path`.
    #[inline]
    #[track_caller]
    fn unix_bind(&self, path: &Path) -> io::Result<OwnedFd> {
        raw::unix_bind(path.as_os_str().as_encoded_bytes())
    }
    /// `socket(2)` and `connect(2)` of a Unix stream socket to `path`.
    #[inline]
    #[track_caller]
    fn unix_connect(&self, path: &Path) -> io::Result<OwnedFd> {
        raw::unix_connect(path.as_os_str().as_encoded_bytes())
    }
    /// `accept4(2)`, close-on-exec.
    #[inline]
    #[track_caller]
    fn unix_accept(&self, listener: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        raw::unix_accept(listener)
    }
    /// `sendmsg(2)` of `bytes` with `fds` as `SCM_RIGHTS`: the bytes sent.
    #[inline]
    #[track_caller]
    fn send_fds(&self, socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
        raw::send_fds(socket, fds, bytes)
    }
    /// `recvmsg(2)` into `buf`, taking up to `max_fds` descriptors: the bytes read and the
    /// descriptors.
    #[inline]
    #[track_caller]
    fn recv_fds(&self, socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
        raw::recv_fds(socket, buf, max_fds)
    }

    /// `shm_open(3)` of `name`, read and write, close-on-exec: a new region, exclusively, mode
    /// `0600`, when `create`; else the region of that name. glibc makes it an `openat` under
    /// `/dev/shm`.
    #[inline]
    #[track_caller]
    fn shm_open(&self, name: &CStr, create: bool) -> io::Result<OwnedFd> {
        raw_shm::shm_open(name, create)
    }
    /// `shm_unlink(3)`.
    #[inline]
    #[track_caller]
    fn shm_unlink(&self, name: &CStr) -> io::Result<()> {
        raw_shm::shm_unlink(name)
    }
    /// `fstat(2)`.
    #[inline]
    #[track_caller]
    fn fstat(&self, fd: BorrowedFd<'_>) -> io::Result<Metadata> {
        raw_fs::fstat(fd)
    }
    /// `fstatfs(2)`.
    #[inline]
    #[track_caller]
    fn fstatfs(&self, fd: BorrowedFd<'_>) -> io::Result<StatFs> {
        raw_fs::fstatfs(fd)
    }
}
