//! The system-call part: `Os`, its resources and its values.
//!
//! `Os` covers every kernel object other than file contents. A world over the real kernel makes
//! the raw call; a simulator passes to the kernel a call whose effect is on the caller's own
//! memory, descriptors or threads, and answers from its model a call whose answer depends on the
//! machine.

mod advice;
mod clone;
mod device;
mod fallible;
mod poll;
mod resource;
mod types;

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    hint,
    ops::Range,
    sync::atomic::{self, AtomicU32, AtomicU64},
};
use std::{io, path::Path, vec, vec::Vec};

pub use self::advice::{Advice, DiscardAdvice, ProcessAdvice};
pub use self::clone::{CloneVm, ClonedExit, ClonedPid};
pub use self::device::{IoasMapFlags, IommuOption, IovaRanges, PageCategories, PageRegion, PageScan, PageScanReport};
use self::fallible::fallible;
pub(crate) use self::fallible::unsupported;
pub use self::poll::{PollFd, PollFlags};
pub use self::resource::{Fd, FdsTruncated, Mapping, UnixSocket};
pub use self::types::{
    Cap, CapSet, CpuSet, DrvInfo, GetrandomFlags, GivenBack, MapFlags, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, Pid, Prot, Pthread, Rlimit,
    RlimitResource, SchedPolicy, Seals, Signal, ThreadMemPolicy, ThreadStack, Uname, Unmapped, WaitResult, Watched,
};
use super::{AsDescriptor, Descriptors, ForkGuard, Worker, WorkerError, WorkerMain};
use crate::{Timestamp, WallClockId, WallTime};

/// Kernel objects other than file contents: mappings, memory policy, descriptors, processes'
/// identities, limits, scheduling, waits, Unix-domain sockets and devices.
///
/// Each method is named by its man page or its request (`dup_cloexec` is `F_DUPFD_CLOEXEC`), never
/// by why a library makes the call.
///
/// # Implementing it
///
/// Every call that can fail has a default answering `ErrorKind::Unsupported`, so a test double
/// implements only the calls its test reaches; the calls that cannot fail (process identity,
/// futex waits and wakes, the fork guard) are required. A call that needs a descriptor takes
/// `&impl AsDescriptor<Self>`: whatever this part reads from its own resources and those its world
/// says cross to it.
///
/// # Mappings and references
///
/// A call on a mapping's range may unmap its pages, change their protection or replace their
/// bytes, so **a Rust reference into a mapping must not live across an `Os` call on that range**;
/// only raw pointers may be held. The calls are safe because a [`Mapping`] hands out no
/// reference: one exists only where the caller's own `unsafe` code made it from
/// [`Mapping::as_ptr`], and that code ends it before the call. A call that takes raw addresses
/// rather than a mapping and changes their contents ([`Os::process_madvise_discard`]) is
/// `unsafe` itself.
pub trait Os: Send + Sync + Sized + Clone + Descriptors {
    /// One `mmap`'d run: unmapped when dropped.
    type Mapping: Mapping;
    /// A descriptor this part made: closed when dropped.
    type Fd: Fd + AsDescriptor<Self>;
    /// A Unix-domain socket this part made.
    type UnixSocket: UnixSocket + AsDescriptor<Self>;
    /// What a long-lived object keeps to know it is in a forked child: [`Os::fork_guard`].
    type ForkGuard: ForkGuard;
    /// A process started by [`Os::fork_worker`]; its descriptor (a pidfd, on Linux) can be
    /// polled for the worker's end.
    type Worker: Worker + AsDescriptor<Self>;

    // ------------------------------------------------------------------ mappings

    fallible! {
        /// Maps `len` bytes of anonymous memory where the kernel chooses (`mmap(2)`).
        ///
        /// In every world, `MAP_FIXED` in `flags` is refused with `EINVAL` and nothing is mapped (a
        /// fixed mapping is [`mmap_fixed`](Os::mmap_fixed)'s, inside a reservation the caller owns),
        /// and a huge-page mapping (`MapFlags::HUGETLB`) is `len` rounded up to whole huge pages, as
        /// the kernel maps it: the mapping's [`len`](Mapping::len) is that run, so its one `munmap`
        /// covers it.
        ///
        /// # Errors
        /// `EINVAL` for `MAP_FIXED`; otherwise as `mmap(2)`.
        fn mmap_anon(&self, len: usize, prot: Prot, flags: MapFlags) -> io::Result<Self::Mapping>;
        /// Maps `len` bytes of anonymous memory at `addr` (`mmap(2)` with `MAP_FIXED_NOREPLACE`):
        /// `EEXIST` when anything is mapped there, so it can unmap nothing.
        ///
        /// In every world, `MAP_FIXED` in `flags` is refused with `EINVAL` and nothing is mapped (a
        /// fixed mapping is [`mmap_fixed`](Os::mmap_fixed)'s, inside a reservation the caller owns),
        /// and a huge-page mapping (`MapFlags::HUGETLB`) is `len` rounded up to whole huge pages, as
        /// the kernel maps it: the mapping's [`len`](Mapping::len) is that run, so its one `munmap`
        /// covers it.
        ///
        /// # Errors
        /// `EINVAL` for `MAP_FIXED`; otherwise as `mmap(2)`.
        fn mmap_anon_at(&self, addr: usize, len: usize, prot: Prot, flags: MapFlags) -> io::Result<Self::Mapping>;
        /// Maps `len` bytes of the file `fd` from `offset` where the kernel chooses (`mmap(2)`).
        ///
        /// In every world, `MAP_FIXED` in `flags` is refused with `EINVAL` and nothing is mapped (a
        /// fixed mapping is [`mmap_fixed`](Os::mmap_fixed)'s, inside a reservation the caller owns),
        /// and a huge-page mapping (of a hugetlbfs file) is `len` rounded up to whole huge pages, as
        /// the kernel maps it: the mapping's [`len`](Mapping::len) is that run, so its one `munmap`
        /// covers it.
        ///
        /// # Errors
        /// `EINVAL` for `MAP_FIXED`; otherwise as `mmap(2)`.
        fn mmap_file(&self, fd: &impl AsDescriptor<Self>, offset: u64, len: usize, prot: Prot, flags: MapFlags) -> io::Result<Self::Mapping>;
    }
    /// Unmaps `range` of the run (`munmap(2)`, offsets in the run): its whole, its head, its tail
    /// or its middle. The runs still mapped come back; on a refusal the mapping comes back whole.
    ///
    /// # Errors
    /// As `munmap(2)`, with the mapping given back.
    fn munmap(&self, map: Self::Mapping, range: Range<usize>) -> GivenBack<Unmapped<Self::Mapping>, Self::Mapping> {
        let _ = (range,);
        Err((unsupported(), map))
    }
    /// Unmaps the one range several adjacent runs cover, in one `munmap(2)` call. The runs must be
    /// contiguous in the order given; on a refusal every mapping comes back, in that order.
    ///
    /// # Errors
    /// As `munmap(2)`; `EINVAL` when the runs are not contiguous, with every mapping given back.
    fn munmap_adjacent(&self, maps: Vec<Self::Mapping>) -> GivenBack<(), Vec<Self::Mapping>> {
        Err((unsupported(), maps))
    }
    /// Maps `fd` over `range` of a reservation the caller owns (`mmap(2)` with `MAP_FIXED`): on
    /// success the same run, its middle now the file. A failed `MAP_FIXED` may have unmapped the
    /// range, and another thread may then map those addresses, so on that path only the head and
    /// tail outside `range` come back; `range` itself is given up and never unmapped by the world.
    ///
    /// # Errors
    ///
    /// As `mmap(2)`, with the reservation's head and tail outside `range`.
    fn mmap_fixed(&self, reservation: Self::Mapping, range: Range<usize>, fd: &impl AsDescriptor<Self>, offset: u64, prot: Prot, flags: MapFlags) -> GivenBack<Self::Mapping, Vec<Self::Mapping>> {
        let _ = (range, fd, offset, prot, flags);
        Err((unsupported(), vec![reservation]))
    }
    fallible! {
        /// Changes the protection of `range` of the run (`mprotect(2)`).
        ///
        /// # Errors
        /// As `mprotect(2)`.
        fn mprotect(&self, map: &Self::Mapping, range: Range<usize>, prot: Prot) -> io::Result<()>;
        /// Writes `range` of the run back to its file (`msync(2)`): with `MS_SYNC`, a durability point.
        ///
        /// # Errors
        /// As `msync(2)`.
        fn msync(&self, map: &Self::Mapping, range: Range<usize>, flags: MsyncFlags) -> io::Result<()>;
        /// Seals `range` of the run (`mseal(2)`): no later unmap, remap or protection change.
        ///
        /// # Errors
        /// As `mseal(2)`.
        fn mseal(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;

        // ------------------------------------------------------------------ advice

        /// Gives `advice` about `range` of the run (`madvise(2)`).
        ///
        /// # Errors
        /// As `madvise(2)`.
        fn madvise(&self, map: &Self::Mapping, range: Range<usize>, advice: Advice) -> io::Result<()>;
        /// Faults `range` of the run in (`madvise(2)` with `MADV_POPULATE_WRITE` or `_READ`): its
        /// `EFAULT` is a would-be `SIGBUS`.
        ///
        /// # Errors
        /// As `madvise(2)`.
        fn madvise_populate(&self, map: &Self::Mapping, range: Range<usize>, write: bool) -> io::Result<()>;
        /// Asks for transparent huge pages over `range` of the run or forbids them (`madvise(2)` with
        /// `MADV_HUGEPAGE` when `huge`, else `MADV_NOHUGEPAGE`).
        ///
        /// # Errors
        /// As `madvise(2)`; `EINVAL` also when the kernel has no transparent huge pages.
        fn madvise_hugepage(&self, map: &Self::Mapping, range: Range<usize>, huge: bool) -> io::Result<()>;
        /// Collapses `range` of the run into transparent huge pages now (`madvise(2)` with
        /// `MADV_COLLAPSE`).
        ///
        /// # Errors
        /// As `madvise(2)`.
        fn madvise_collapse(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
        /// Installs guard pages over `range` of the run (`madvise(2)` with `MADV_GUARD_INSTALL`): a
        /// touch of the range raises `SIGSEGV`.
        ///
        /// # Errors
        /// As `madvise(2)`.
        fn madvise_guard_install(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
        /// Advises the kernel on `ranges` (each `(address, length)`) of the process `pidfd` names, in
        /// one `process_madvise(2)` call of at most `IOV_MAX` ranges, and returns the bytes advised.
        ///
        /// Safe on any range: a [`ProcessAdvice`] changes how the kernel holds the pages, never what
        /// they read. The advice that discards contents is [`Os::process_madvise_discard`].
        ///
        /// # Errors
        ///
        /// As `process_madvise(2)`; `EINVAL` past `IOV_MAX` ranges.
        fn process_madvise(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: ProcessAdvice) -> io::Result<usize>;
        /// Discards the contents of `ranges` (each `(address, length)`) of the calling process, in
        /// one `process_madvise(2)` call of at most `IOV_MAX` ranges, and returns the bytes advised.
        /// Afterwards an anonymous page reads zeroes and a file page reads the file.
        ///
        /// `pidfd` names the calling process (a pidfd of it, or a kernel sentinel such as
        /// `PIDFD_SELF`); the kernel refuses a [`DiscardAdvice`] for any other process with `EINVAL`.
        ///
        /// # Safety
        ///
        /// Every byte of `ranges` is memory the caller reaches only through raw pointers (a run of an
        /// [`Os::Mapping`], say): no Rust reference (`&T`, `&mut T`, a slice) points into it while the
        /// call runs or is used afterwards expecting the old bytes, and no memory Rust manages (a heap
        /// allocation, a stack, a static, a value another type owns) lies in it.
        ///
        /// # Errors
        ///
        /// As `process_madvise(2)`; `EINVAL` past `IOV_MAX` ranges, or for another process.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn process_madvise_discard(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: DiscardAdvice) -> io::Result<usize>;

        // ------------------------------------------------------------------ residency and locking

        /// Writes which pages of `range` of the run are resident into `out` (`mincore(2)`): one byte
        /// per page, bit 0 set when resident.
        ///
        /// # Errors
        /// As `mincore(2)`; `EINVAL` when `out` is shorter than the range's pages.
        fn mincore(&self, map: &Self::Mapping, range: Range<usize>, out: &mut [u8]) -> io::Result<()>;
        /// Scans `range` of the run's page tables (`ioctl` `PAGEMAP_SCAN` on `/proc/self/pagemap`,
        /// opened for the call) and returns the regions of pages `scan` matches, with their
        /// categories, and the offset where the walk stopped: the range's end when it walked it all,
        /// earlier when `scan`'s regions or pages ran out, where the next scan resumes.
        ///
        /// Read-only: the scan write-protects nothing and changes no page.
        ///
        /// # Errors
        /// As `PAGEMAP_SCAN(2const)`: `EINVAL` for a range whose start is not page-aligned.
        fn pagemap_scan(&self, map: &Self::Mapping, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport>;
        /// Scans the page tables of `addresses`, a range of this process's address space that no
        /// mapping of the world owns (a driver's allocation, a library's arena), as
        /// [`pagemap_scan`](Self::pagemap_scan) scans a run; the report's regions are addresses.
        ///
        /// Safe for any range: the scan reads page tables only, write-protects nothing and touches
        /// no byte of the range, and an address nothing maps is a gap in the report. A test world
        /// scans the real tables, with no model of its own, and declines a range that holds one of
        /// its own mappings, whose pages only [`pagemap_scan`](Self::pagemap_scan) answers as the
        /// model has them.
        ///
        /// ```ignore
        /// let (start, len) = driver_block.span();
        /// let report = w.os().pagemap_scan_addresses(start..start + len, &scan)?;
        /// ```
        ///
        /// # Errors
        /// As `PAGEMAP_SCAN(2const)`: `EINVAL` for a range whose start is not page-aligned, or that
        /// passes the end of the address space.
        fn pagemap_scan_addresses(&self, addresses: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport>;
        /// Locks `range` of the run in memory (`mlock(2)`).
        ///
        /// # Errors
        /// As `mlock(2)`: `ENOMEM` past `RLIMIT_MEMLOCK` without `CAP_IPC_LOCK`, `EPERM` when it is 0.
        fn mlock(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
        /// Locks `range` of the run in memory (`mlock2(2)`), as each page is faulted in when `on_fault`
        /// (`MLOCK_ONFAULT`).
        ///
        /// # Errors
        /// As `mlock2(2)`.
        fn mlock2(&self, map: &Self::Mapping, range: Range<usize>, on_fault: bool) -> io::Result<()>;
        /// Unlocks `range` of the run (`munlock(2)`).
        ///
        /// # Errors
        /// As `munlock(2)`.
        fn munlock(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
        /// Locks `range` of the calling thread's stack in memory (`mlock(2)`), offsets from `stack`'s
        /// lowest address: a hot thread's stack, which no world mapping holds.
        ///
        /// Safe on any range of it: locking changes no byte, and the range is the stack
        /// [`Os::pthread_getattr_np`] reported.
        ///
        /// # Errors
        /// As `mlock(2)`; `EINVAL` when `range` is not inside the stack.
        fn mlock_stack(&self, stack: &ThreadStack, range: Range<usize>) -> io::Result<()>;
        /// Unlocks `range` of the calling thread's stack (`munlock(2)`), as [`Os::mlock_stack`] names it.
        ///
        /// # Errors
        /// As `munlock(2)`; `EINVAL` when `range` is not inside the stack.
        fn munlock_stack(&self, stack: &ThreadStack, range: Range<usize>) -> io::Result<()>;
        /// Writes which pages of `range` of the calling thread's stack are resident into `out`
        /// (`mincore(2)`), as [`Os::mlock_stack`] names the range: one byte per page.
        ///
        /// # Errors
        /// As `mincore(2)`; `EINVAL` when `range` is not inside the stack or `out` is shorter than its
        /// pages.
        fn mincore_stack(&self, stack: &ThreadStack, range: Range<usize>, out: &mut [u8]) -> io::Result<()>;
        /// Locks the process's pages in memory as `flags` say (`mlockall(2)`).
        ///
        /// # Errors
        /// As `mlockall(2)`.
        fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()>;
        /// Unlocks every page of the process (`munlockall(2)`).
        ///
        /// # Errors
        /// As `munlockall(2)`.
        fn munlockall(&self) -> io::Result<()>;

        // ------------------------------------------------------------------ NUMA policy

        /// Binds `range` of the run to `policy` over `nodes` (`mbind(2)`).
        ///
        /// # Errors
        /// As `mbind(2)`: `EINVAL` when no node of `nodes` is online.
        fn mbind(&self, map: &Self::Mapping, range: Range<usize>, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()>;
        /// Sets the calling thread's memory policy, its mode flags and its nodes (`set_mempolicy(2)`).
        ///
        /// # Errors
        /// As `set_mempolicy(2)`: `EINVAL` for both `STATIC_NODES` and `RELATIVE_NODES`, for
        /// `NUMA_BALANCING` with a mode other than `Bind` or `PreferredMany`, and when no node of
        /// `nodes` is online.
        fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()>;
        /// Returns the calling thread's memory policy with its mode flags and nodes
        /// (`get_mempolicy(2)`).
        ///
        /// Named `get_` after the kernel's call, an exception to the no-`get_` getter rule: `Os`
        /// names its calls as the kernel does, so each is found by its man page's name.
        ///
        /// # Errors
        /// As `get_mempolicy(2)`.
        fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy>;
        /// Moves or queries `pages` (addresses) of the process `pid` (`None`: the caller)
        /// (`move_pages(2)`): with `nodes`, move each to its node; without, report each page's node.
        /// `status` gets each page's node or negative errno.
        ///
        /// # Errors
        /// As `move_pages(2)`; `EINVAL` when the slices' lengths differ.
        fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()>;

        // ------------------------------------------------------------------ memory objects

        /// Creates an anonymous memory file named `name` (`memfd_create(2)`).
        ///
        /// # Errors
        /// As `memfd_create(2)`.
        fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<Self::Fd>;
        /// Adds `seals` to a memfd (`fcntl(2)` `F_ADD_SEALS`).
        ///
        /// # Errors
        /// As `fcntl(2)`.
        fn add_seals(&self, fd: &impl AsDescriptor<Self>, seals: Seals) -> io::Result<()>;
        /// Returns a memfd's seals (`fcntl(2)` `F_GET_SEALS`).
        ///
        /// Named `get_` after the kernel's command, an exception to the no-`get_` getter rule, beside
        /// `add_seals` (`F_ADD_SEALS`): `Os` names its calls as the kernel does.
        ///
        /// # Errors
        /// As `fcntl(2)`.
        fn get_seals(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Seals>;
        /// Creates a secret memory file, close-on-exec (`memfd_secret(2)`).
        ///
        /// # Errors
        /// As `memfd_secret(2)`: `ENOSYS` when the kernel has secret memory off.
        fn memfd_secret(&self) -> io::Result<Self::Fd>;

        // ------------------------------------------------------------------ descriptors

        /// Duplicates `fd` (`dup(2)`).
        ///
        /// # Errors
        /// As `dup(2)`.
        fn dup(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Self::Fd>;
        /// Duplicates `fd`, close-on-exec (`fcntl(2)` `F_DUPFD_CLOEXEC`).
        ///
        /// # Errors
        /// As `fcntl(2)`.
        fn dup_cloexec(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Self::Fd>;
        /// Returns `fd`'s file status flags and access mode (`fcntl(2)` `F_GETFL`).
        ///
        /// # Errors
        /// As `fcntl(2)`.
        fn fcntl_getfl(&self, fd: &impl AsDescriptor<Self>) -> io::Result<i32>;
        /// Returns `fd`'s descriptor flags, `FD_CLOEXEC` (`fcntl(2)` `F_GETFD`).
        ///
        /// # Errors
        /// As `fcntl(2)`.
        fn fcntl_getfd(&self, fd: &impl AsDescriptor<Self>) -> io::Result<i32>;
        /// Compares two descriptors of this process (`kcmp(2)` `KCMP_FILE`): `Equal` when they share
        /// one open file description.
        ///
        /// # Errors
        /// As `kcmp(2)`.
        fn kcmp_file(&self, a: &impl AsDescriptor<Self>, b: &impl AsDescriptor<Self>) -> io::Result<Ordering>;
        /// Closes a descriptor this part made (`close(2)`), its answer seen (a `Drop` cannot see it).
        ///
        /// # Errors
        /// As `close(2)`; the descriptor is gone whatever the answer.
        fn close(&self, fd: Self::Fd) -> io::Result<()>;
    }

    // ------------------------------------------------------------------ the wall clock

    /// Returns the wall clock `clock` reads (`clock_gettime(2)`): the calendar time, stepped by an
    /// operator or by NTP. It is never a deadline; `w.clock().now()` is the deadline clock.
    fn clock_gettime(&self, clock: WallClockId) -> WallTime;

    // ------------------------------------------------------------------ processes

    /// Returns the caller's PID in its namespace (`getpid(2)`; the PID map's, in a test world).
    fn getpid(&self) -> Pid;
    /// Returns the parent's PID (`getppid(2)`).
    fn getppid(&self) -> Pid;
    /// Returns the calling thread's id (`gettid(2)`).
    fn gettid(&self) -> Pid;
    fallible! {
        /// Opens a pidfd of process `pid` (`pidfd_open(2)`).
        ///
        /// # Errors
        /// As `pidfd_open(2)`: `ESRCH` for a process that is gone.
        fn pidfd_open(&self, pid: Pid) -> io::Result<Self::Fd>;
        /// Sends `signal` to one process (`kill(2)`). A stop signal aimed at a participant of a test
        /// world is refused.
        ///
        /// # Errors
        /// As `kill(2)`.
        fn kill(&self, pid: Pid, signal: Signal) -> io::Result<()>;
        /// Lets KSM merge all of the process's anonymous memory, or stops it (`prctl(2)`
        /// `PR_SET_MEMORY_MERGE`).
        ///
        /// # Errors
        /// As `prctl(2)`.
        fn prctl_set_memory_merge(&self, on: bool) -> io::Result<()>;
        /// Returns whether KSM may merge the process's anonymous memory (`prctl(2)`
        /// `PR_GET_MEMORY_MERGE`).
        ///
        /// # Errors
        /// As `prctl(2)`.
        fn prctl_get_memory_merge(&self) -> io::Result<bool>;
        /// Disables transparent huge pages for the process, or enables them (`prctl(2)`
        /// `PR_SET_THP_DISABLE`).
        ///
        /// # Errors
        /// As `prctl(2)`.
        fn prctl_set_thp_disable(&self, on: bool) -> io::Result<()>;
        /// Returns whether transparent huge pages are disabled for the process (`prctl(2)`
        /// `PR_GET_THP_DISABLE`).
        ///
        /// # Errors
        /// As `prctl(2)`.
        fn prctl_get_thp_disable(&self) -> io::Result<bool>;
        /// Returns the calling thread's stack bounds (`pthread_getattr_np(3)`).
        ///
        /// # Errors
        /// As `pthread_getattr_np(3)`.
        fn pthread_getattr_np(&self) -> io::Result<ThreadStack>;
    }
    /// Returns the calling thread's handle (`pthread_self(3)`).
    fn pthread_self(&self) -> Pthread;
    /// Starts a helper that runs `body(arg)` on `stack` sharing the caller's memory (`clone(2)` with
    /// `CLONE_VM`, and what `flags` add: [`CloneVm::VFORK`] suspends the calling thread until the
    /// helper exits). The helper is no participant: it is waited for once, by
    /// [`Os::waitpid_wall`], and with no exit signal (the default) no other wait sees it.
    ///
    /// # Safety
    ///
    /// - `stack` is a writable mapping that nothing else uses (no other helper, no Rust reference
    ///   into it) and that stays mapped until `waitpid_wall` has returned for this helper; the
    ///   helper's stack grows down from its end.
    /// - `body` is sound to run on `arg` while sharing the caller's memory and its thread pointer
    ///   (no `CLONE_SETTLS`): it touches no thread-local (`errno` is the calling thread's while
    ///   that thread is suspended under `VFORK`), takes no lock, allocates nothing, never unwinds,
    ///   and reaches only memory the caller arranged for it through `arg`.
    /// - Without `VFORK` the caller runs on concurrently: memory both touch is accessed atomically
    ///   or by one side at a time, as between two threads.
    ///
    /// # Errors
    /// As `clone(2)`: `EAGAIN` past `RLIMIT_NPROC`, `ENOMEM`.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, arg: *mut c_void, stack: &Self::Mapping, flags: CloneVm) -> io::Result<ClonedPid> {
        let _ = (body, arg, stack, flags);
        Err(unsupported())
    }
    fallible! {
        /// Waits for the helper `pid` to end and reaps it (`waitpid(2)` with `__WALL`, retried on
        /// `EINTR`), and returns how it ended.
        ///
        /// # Errors
        /// As `waitpid(2)`: `ECHILD` when the helper was reaped already (by a `__WALL` wait elsewhere).
        fn waitpid_wall(&self, pid: ClonedPid) -> io::Result<ClonedExit>;

        // ------------------------------------------------------------------ identity and limits

        /// Returns the kernel's identity (`uname(2)`).
        ///
        /// # Errors
        /// As `uname(2)`.
        fn uname(&self) -> io::Result<Uname>;
        /// Returns `resource`'s limits (`getrlimit(2)`).
        ///
        /// # Errors
        /// As `getrlimit(2)`.
        fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit>;
        /// Sets `resource`'s limits (`setrlimit(2)`).
        ///
        /// # Errors
        /// As `setrlimit(2)`: `EPERM` raising the hard limit without `CAP_SYS_RESOURCE`.
        fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()>;
    }
    /// Returns the effective user id (`geteuid(2)`).
    fn geteuid(&self) -> u32;
    /// Returns the real user id (`getuid(2)`).
    fn getuid(&self) -> u32;
    fallible! {
        /// Returns the calling thread's effective capabilities (`capget(2)`).
        ///
        /// # Errors
        /// As `capget(2)`.
        fn capget(&self) -> io::Result<CapSet>;

        // ------------------------------------------------------------------ scheduling

        /// Sets the CPUs `pid` may run on (`sched_setaffinity(2)`; `None`: the calling thread).
        ///
        /// # Errors
        /// As `sched_setaffinity(2)`: `EINVAL` when no CPU of `set` is online and allowed.
        fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()>;
        /// Returns the CPUs `pid` may run on (`sched_getaffinity(2)`; `None`: the calling thread).
        ///
        /// # Errors
        /// As `sched_getaffinity(2)`.
        fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet>;
        /// Sets `pid`'s scheduling policy and priority (`sched_setscheduler(2)`; `None`: the calling
        /// thread).
        ///
        /// # Errors
        /// As `sched_setscheduler(2)`: `EPERM` for a real-time policy without `CAP_SYS_NICE` past
        /// `RLIMIT_RTPRIO`.
        fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()>;
        /// Returns `pid`'s scheduling policy (`sched_getscheduler(2)`; `None`: the calling thread).
        ///
        /// # Errors
        /// As `sched_getscheduler(2)`.
        fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy>;
        /// Returns the CPU the calling thread runs on (`sched_getcpu(3)`).
        ///
        /// # Errors
        /// As `getcpu(2)`.
        fn sched_getcpu(&self) -> io::Result<u32>;
        /// Sets `pid`'s nice value (`setpriority(2)`; `None`: the calling thread).
        ///
        /// # Errors
        /// As `setpriority(2)`: `EACCES` lowering it past `RLIMIT_NICE` without `CAP_SYS_NICE`.
        fn setpriority(&self, pid: Option<Pid>, nice: i32) -> io::Result<()>;
    }

    // ------------------------------------------------------------------ waits

    /// Waits while `*word == expected`, until a wake or `deadline` on the world's clock
    /// (`futex(FUTEX_WAIT)` on a shared word).
    fn futex_wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Timestamp>) -> WaitResult;
    /// Wakes up to `n` waiters on `word`; returns how many were woken.
    fn futex_wake(&self, word: &AtomicU32, n: u32) -> u32;
    /// Returns when `*word != expected`. The default is a busy loop; a simulator that schedules
    /// threads overrides it to yield to the writer.
    fn spin_wait(&self, word: &AtomicU32, expected: u32) {
        while word.load(atomic::Ordering::Acquire) == expected {
            hint::spin_loop();
        }
    }
    /// Waits as [`Os::spin_wait`] does, on a 64-bit word.
    fn spin_wait64(&self, word: &AtomicU64, expected: u64) {
        while word.load(atomic::Ordering::Acquire) == expected {
            hint::spin_loop();
        }
    }
    /// Returns when `done()` holds, re-evaluated whenever a watched word changes. The default is
    /// `while !done() { spin_loop() }`.
    fn spin_until(&self, watch: &[Watched<'_>], mut done: impl FnMut() -> bool) {
        let _ = watch;
        while !done() {
            hint::spin_loop();
        }
    }
    fallible! {
        /// Waits until a descriptor of `fds` is ready as its entry asks, or the world's clock reaches
        /// `deadline` (`None`: no deadline; now: a look that does not wait), and returns how many are
        /// ready, each entry's [`PollFd::revents`] set (`ppoll(2)`).
        ///
        /// # Errors
        /// As `poll(2)`: `EINTR` when a signal arrives first, `EINVAL` past `RLIMIT_NOFILE` entries.
        fn poll(&self, fds: &mut [PollFd<'_, Self>], deadline: Option<Timestamp>) -> io::Result<usize>;

        // ------------------------------------------------------------------ Unix-domain sockets

        /// Creates a connected pair of Unix sockets (`socketpair(2)` `AF_UNIX`, `SOCK_SEQPACKET`,
        /// close-on-exec).
        ///
        /// # Errors
        /// As `socketpair(2)`.
        fn unix_pair(&self) -> io::Result<(Self::UnixSocket, Self::UnixSocket)>;
        /// Listens on a Unix socket at `path` (`socket(2)` `AF_UNIX` `SOCK_SEQPACKET`, `bind(2)`,
        /// `listen(2)`).
        ///
        /// # Errors
        /// As `bind(2)` and `listen(2)`.
        fn unix_bind(&self, path: &Path) -> io::Result<Self::UnixSocket>;
        /// Connects to the Unix socket at `path` (`socket(2)` `AF_UNIX` `SOCK_SEQPACKET`,
        /// `connect(2)`).
        ///
        /// # Errors
        /// As `connect(2)`.
        fn unix_connect(&self, path: &Path) -> io::Result<Self::UnixSocket>;
        /// Accepts a connection on a listening socket, close-on-exec (`accept4(2)`).
        ///
        /// # Errors
        /// As `accept(2)`.
        fn unix_accept(&self, listener: &Self::UnixSocket) -> io::Result<Self::UnixSocket>;
        /// Sends `bytes` with `fds` as `SCM_RIGHTS` (`sendmsg(2)`), and returns the bytes sent.
        ///
        /// # Errors
        /// As `sendmsg(2)`.
        fn send_fds(&self, socket: &Self::UnixSocket, fds: &[&dyn AsDescriptor<Self>], bytes: &[u8]) -> io::Result<usize>;
        /// Receives one message into `buf` with at most `max_fds` descriptors (`recvmsg(2)`,
        /// `SCM_RIGHTS`, close-on-exec), and returns the bytes received and the descriptors.
        ///
        /// # Errors
        /// As `recvmsg(2)`; and [`FdsTruncated`] (inside the `io::Error`, kind `Other`) when the
        /// message carried more descriptors than `max_fds`, holding those that arrived. The cut
        /// holds this part's own descriptors, `FdsTruncated<Self::Fd>`: a part forwarding to
        /// another part's `recv_fds` makes its cut its own with [`FdsTruncated::rewrap`].
        fn recv_fds(&self, socket: &Self::UnixSocket, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<Self::Fd>)>;

        // ------------------------------------------------------------------ devices and randomness

        /// Returns the driver information of interface `ifname` (`ioctl` `SIOCETHTOOL` with
        /// `ETHTOOL_GDRVINFO`): the kernel's `struct ethtool_drvinfo`.
        ///
        /// # Errors
        /// As the `ioctl`: `ENODEV` for an interface that does not exist.
        fn ethtool_drvinfo(&self, ifname: &str) -> io::Result<DrvInfo>;
        /// Reads IOMMUFD option `option` of object `object_id` (`set` `None`, `IOMMU_OPTION_OP_GET`),
        /// or sets it (`IOMMU_OPTION_OP_SET`), and returns its value after (`ioctl` `IOMMU_OPTION`).
        ///
        /// # Safety
        ///
        /// `iommufd` is a descriptor of `/dev/iommu`: a descriptor of another driver may read the
        /// request number as its own request and write past the argument.
        ///
        /// # Errors
        /// As `IOMMU_OPTION`: `EOPNOTSUPP` for an option the kernel lacks.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn iommufd_option(&self, iommufd: &impl AsDescriptor<Self>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64>;
        /// Returns the IOVA ranges IOAS `ioas_id` can map and the alignment a map needs (`ioctl`
        /// `IOMMU_IOAS_IOVA_RANGES`, asked again with room for as many ranges as the kernel's
        /// `EMSGSIZE` reports).
        ///
        /// # Safety
        ///
        /// As [`Os::iommufd_option`]: `iommufd` is a descriptor of `/dev/iommu`.
        ///
        /// # Errors
        /// As `IOMMU_IOAS_IOVA_RANGES`: `ENOENT` for no such IOAS.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn iommufd_iova_ranges(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32) -> io::Result<IovaRanges>;
        /// Maps `range` of the run into IOAS `ioas_id` for a device (`ioctl` `IOMMU_IOAS_MAP`), at
        /// `iova` with [`IoasMapFlags::FIXED_IOVA`], and returns the IOVA it landed at. The kernel pins
        /// the pages, charged against `RLIMIT_MEMLOCK` as the context's `RlimitMode` says.
        ///
        /// # Safety
        ///
        /// `iommufd` is a descriptor of `/dev/iommu`, as [`Os::iommufd_option`]. While the range stays
        /// mapped [`WRITEABLE`](IoasMapFlags::WRITEABLE), the device may write it at any moment, so no
        /// Rust reference points into it until [`Os::iommufd_unmap`] returns.
        ///
        /// # Errors
        /// As `IOMMU_IOAS_MAP`: `ENOMEM` past `RLIMIT_MEMLOCK`, `EEXIST` for a fixed IOVA in use.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn iommufd_map(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, map: &Self::Mapping, range: Range<usize>, iova: u64, flags: IoasMapFlags) -> io::Result<u64>;
        /// Unmaps `length` bytes at `iova` from IOAS `ioas_id` (`ioctl` `IOMMU_IOAS_UNMAP`), and returns
        /// the bytes unmapped.
        ///
        /// # Safety
        ///
        /// As [`Os::iommufd_option`]: `iommufd` is a descriptor of `/dev/iommu`.
        ///
        /// # Errors
        /// As `IOMMU_IOAS_UNMAP`: `ENOENT` when nothing is mapped there.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn iommufd_unmap(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64>;
        /// Maps `range` of the run for an FPGA port's accelerator (`ioctl` `DFL_FPGA_PORT_DMA_MAP`),
        /// and returns the IOVA the port gave it. The kernel pins the pages, charged against
        /// `RLIMIT_MEMLOCK`.
        ///
        /// # Safety
        ///
        /// `port` is a descriptor of a DFL FPGA port (`/dev/dfl-port.N`): a descriptor of another
        /// driver may read the request number as its own. While the range stays mapped the
        /// accelerator may write it at any moment, so no Rust reference points into it until
        /// [`Os::dfl_port_dma_unmap`] returns.
        ///
        /// # Errors
        /// As `DFL_FPGA_PORT_DMA_MAP`: `ENOMEM` past `RLIMIT_MEMLOCK`, `EINVAL` for a range that is
        /// not page-aligned.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn dfl_port_dma_map(&self, port: &impl AsDescriptor<Self>, map: &Self::Mapping, range: Range<usize>) -> io::Result<u64>;
        /// Unmaps the port's map at `iova` (`ioctl` `DFL_FPGA_PORT_DMA_UNMAP`).
        ///
        /// # Safety
        ///
        /// As [`Os::dfl_port_dma_map`]: `port` is a descriptor of a DFL FPGA port.
        ///
        /// # Errors
        /// As `DFL_FPGA_PORT_DMA_UNMAP`: `EINVAL` when nothing is mapped at `iova`.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn dfl_port_dma_unmap(&self, port: &impl AsDescriptor<Self>, iova: u64) -> io::Result<()>;
        /// Fills `buf` with random bytes (`getrandom(2)`), and returns the bytes written.
        ///
        /// # Errors
        /// As `getrandom(2)`.
        fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize>;
    }

    // ------------------------------------------------------------------ fork detection and workers

    /// Returns a guard dated to this process (to this world, in a simulator): a long-lived object
    /// keeps it from construction and checks it before using what it owns.
    fn fork_guard(&self) -> Self::ForkGuard;

    /// Starts a worker process that runs `M`'s [`WorkerMain::main`] with `data` and its own
    /// copies of `fds`, and returns it: `os.fork_worker::<Quote>(b"SPX", &[&file])`.
    ///
    /// # Errors
    ///
    /// [`WorkerError`]; [`WorkerError::may_have_run`] says whether the request may be made again.
    fn fork_worker<M: WorkerMain<Self>>(&self, data: &[u8], fds: &[&dyn AsDescriptor<Self>]) -> Result<Self::Worker, WorkerError> {
        let _ = (data, fds);
        Err(WorkerError::Unavailable(unsupported()))
    }
}
