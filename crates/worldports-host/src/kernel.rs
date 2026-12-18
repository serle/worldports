//! `Kernel`: the system calls `Host`'s parts are built on, as a trait a test or a simulator can
//! substitute; `Linux`, the running kernel; and the running kernel's version, read once.

mod device;
mod device_rows;
mod entered;
mod fact_rows;
mod file_rows;
mod files;
mod hooks;
mod linux;
mod memory_rows;
mod net_rows;
mod process_rows;
mod raw_call;
mod raw_calls;
mod ring_rows;
mod running;
mod sharing_rows;
mod signal_rows;
mod spawn_rows;
mod vfio_rows;

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    fmt,
    num::NonZeroUsize,
    ops::Range,
    ptr::NonNull,
    time::Duration,
};
use std::{
    io::{self, IoSlice, IoSliceMut},
    net::SocketAddr,
    os::fd::{BorrowedFd, OwnedFd, RawFd},
    path::{Path, PathBuf},
    thread,
    vec::Vec,
};

use worldports::{
    AltStack, CallFacts, CapSet, CloneVm, Cns, CpuSet, Dcb, DeviceRegion, DevlinkHandle, DevlinkInfo, DevlinkPort, DevmemFragment, DevmemTokens, DflIrq, DflPortInfo, EncryptionKey, EncryptionPolicy,
    EswitchMode, EthtoolChannels, EthtoolDrvInfo, EthtoolFeature, EthtoolRingSizes, EthtoolRings, EthtoolTsInfo, EventfdFlags, ExitStatus, FallocateFlags, FileFlags, FileTimes, GetrandomFlags,
    IdentifyPage, Interface, IoasMapFlags, IommuOption, IovaRanges, KernelVersion, KeyStatus, Link, MapFlags, MaskHow, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, Metadata, MlockAllFlags,
    MoveFlags, MsyncFlags, NetAddr, NetdevQueue, NodeMask, PageScan, PageScanReport, Pgid, PhcOffset, PhcTime, Pid, Prot, Pthread, QueueBindings, QueueType, RdmaDev, RdmaSys, Reach, RecvMsg,
    RenameFlags, Rlimit, RlimitResource, RwFlags, SchedPolicy, SendMsg, Shutdown, SigAction, Signal, SignalSet, SockOpt, SocketDomain, SocketKind, StatFs, Statx, StatxMask, SyncRangeFlags,
    SystemCall, ThreadMemPolicy, ThreadStack, Tid, TxReport, Uname, VfioDeviceInfo, VfioDmaFlags, VfioIrqInfo, Vma, WallClockId, WallTime, XdpBind, XdpCaps,
};

pub use self::device::DeviceLinux;
pub(crate) use self::device::has;
use self::device_rows::device_rows;
pub(crate) use self::entered::{Entered, Release, answer_of};
use self::fact_rows::fact_rows;
use self::file_rows::file_rows;
pub use self::hooks::{Leaked, SiteObserver, TypedCall};
pub use self::linux::Linux;
pub(crate) use self::linux::timespec;
use self::memory_rows::memory_rows;
use self::net_rows::net_rows;
use self::process_rows::process_rows;
pub use self::raw_call::RawCall;
pub use self::raw_calls::{RAW_CALLS, RawCalls};
use self::ring_rows::ring_rows;
pub use self::running::StartupError;
pub use self::running::running_kernel;
pub(crate) use self::running::{backstop, check_of, seeded_on};
use self::sharing_rows::sharing_rows;
use self::signal_rows::signal_rows;
use self::spawn_rows::spawn_rows;
use self::vfio_rows::vfio_rows;
use crate::SpawnPlan;
use crate::linux::{
    fs as raw_fs, net as raw_net,
    net::{NameLookup, XdpRing},
    os as raw,
    os::EpollCtl,
    os::{RingMemory, RingParams, RingRegister, ZcrxRegistered, ZcrxRequest},
    shm as raw_shm, signal as raw_signal, spawn as raw_spawn, storage as raw_storage,
};
pub use crate::linux::{fs::OfdCommand, os::Fcntl, os::Prctl};

/// The error a refused real call answers: `Unsupported`, naming the call.
#[cold]
#[inline(never)]
pub(crate) fn refused(call: RawCall) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, RefusedCall(call))
}

/// Stops the program at a real call or wait its kernel refused and whose caller cannot be told:
/// a simulator that did not override a part it must.
///
/// # Panics
///
/// Always.
#[cold]
#[inline(never)]
#[track_caller]
pub(crate) fn refused_sure(call: RawCall) -> ! {
    panic!("the kernel refused the real `{call}`, and its caller has no error to be told: override the call that makes it")
}

/// Tells `kernel` that `call`, which cannot fail, starts.
///
/// # Panics
///
/// When the kernel refuses it: a call with no error has no answer for a refusal. On a thread
/// that is already unwinding the refusal is dropped and the call is made, since a second panic
/// would end the process.
#[inline(always)]
#[track_caller]
pub(crate) fn enter_sure<K: Kernel>(kernel: &K, call: &TypedCall<'_>) {
    if let Err(e) = kernel.enter(call)
        && !thread::panicking()
    {
        panic!("`{}` cannot fail, and the kernel refused it: {e}", call.entry());
    }
}

/// Makes the typed call `C`, which cannot fail, around `body`, between the kernel's `enter` and
/// `leave`.
///
/// # Panics
///
/// As [`enter_sure`].
#[inline(always)]
#[track_caller]
pub(crate) fn sure<K: Kernel, C: SystemCall, T>(kernel: &K, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> T) -> T {
    let call = TypedCall::system::<C>(detail);
    enter_sure(kernel, &call);
    let entered = Entered::new(kernel, &call);
    let answer = body();
    entered.leave(Ok(()));
    answer
}

/// Makes the typed call `C`, which cannot fail and whose `body` is the real `real`, a call with no
/// `Kernel` method: between the kernel's `enter` and `leave`, if the kernel admits it.
///
/// # Panics
///
/// As [`enter_sure`], and through [`refused_sure`] when the kernel does not admit `real`: the
/// call is then left as one that unwound.
#[inline(always)]
#[track_caller]
pub(crate) fn sure_real<K: Kernel, C: SystemCall, T>(kernel: &K, real: RawCall, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> T) -> T {
    let call = TypedCall::system::<C>(detail);
    enter_sure(kernel, &call);
    let entered = Entered::new(kernel, &call);
    if !kernel.admits_real(real) {
        refused_sure(real);
    }
    let answer = body();
    entered.leave(Ok(()));
    answer
}

/// Makes the release `entry` of a resource (a row of [`RAW_CALLS`]: `LibcFd::drop`) around `body`,
/// between the kernel's `enter` and `leave`: a call that is made whatever `enter` answers, since a
/// drop has nobody to give a refusal to. `may_wait` says whether the release waits for the kernel
/// to finish with the resource.
#[inline(always)]
pub(crate) fn released<K: Kernel>(kernel: &K, entry: &'static str, may_wait: bool, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> io::Result<()>) {
    let facts = CallFacts {
        codes: &[],
        may_wait,
        moves_ownership: true,
        scheduling_point: false,
    };
    let call = TypedCall::new(entry, facts, detail).always();
    let release = Release::new(kernel, &call, body);
    let _ = kernel.enter(&call);
    drop(release);
}

/// Makes typed call `C`, a report that is made whatever `enter` answers, as a drop may make it:
/// tells the kernel of `resource` between its `enter` and `leave`.
#[cold]
#[inline(never)]
#[track_caller]
pub(crate) fn reported<K: Kernel, C: SystemCall>(kernel: &K, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, resource: Leaked<'_>) {
    let call = TypedCall::system::<C>(detail).always();
    let _ = kernel.enter(&call);
    let entered = Entered::new(kernel, &call);
    kernel.leak(resource);
    entered.leave(Ok(()));
}

/// Why a real call answered `Unsupported`: its kernel does not admit it.
#[derive(Debug, thiserror::Error)]
#[error("the kernel does not admit the real `{0}`")]
pub struct RefusedCall(pub RawCall);

/// Returns early from a `Kernel` default body when the kernel does not admit its real call: with
/// [`refused`] from a fallible call, through [`refused_sure`] from one that cannot fail.
macro_rules! admit {
    ($kernel:ident, $call:ident) => {
        if !$kernel.admits_real(RawCall::$call) {
            return Err(refused(RawCall::$call));
        }
    };
    (@sure $kernel:ident, $call:ident) => {
        if !$kernel.admits_real(RawCall::$call) {
            refused_sure(RawCall::$call);
        }
    };
}

/// The `EINVAL` of a range that passes the top of the address space.
fn wraps(addr: NonNull<u8>, len: usize) -> io::Result<()> {
    addr.addr().get().checked_add(len).map(drop).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))
}

/// The system calls `Host`'s typed parts ([`LibcOs`](crate::LibcOs),
/// [`PosixShm`](struct@crate::PosixShm)) are built on: one method per call, named after it.
///
/// **Two levels to substitute at.** A world that implements `World` itself controls everything.
/// A `Kernel` keeps `Host`'s typed logic (range checks, `HandBackError`, descriptor conversion,
/// rounding to whole pages) and replaces only the calls under it: a test that needs "the third
/// `munmap` fails with `ENOMEM`" wraps [`Linux`] in a few lines and keeps every real code path
/// above it.
///
/// **Every method has a default: the real call, if the kernel admits it.** [`Linux`] is the trait
/// with nothing overridden, admitting every call. A wrapper overrides the calls it changes and
/// inherits the real system for the rest; [`admits_real`](Self::admits_real), which has no
/// default, says whether an inherited call or a typed part's wait may run for real. A simulator
/// answers `false`, so a call it forgets to override answers `Unsupported` (or, where its caller
/// cannot be told, panics naming it) instead of reaching the real kernel.
///
/// **The typed call announces itself.** Each method of the typed parts calls
/// [`enter`](Self::enter) with its catalogue entry (`os.munmap`) before its first raw call, and
/// [`leave`](Self::leave) after its last, so a fault fires by the typed call, whatever raw calls it
/// makes. An `Err` from `enter` is returned by the typed call through its own error convention
/// (a `HandBackError` gives the resource back), and the call has no effect.
///
/// **The waits.** A wait (on a descriptor or a ring: `os.poll_by`, `os.poller_wait_by`,
/// `os.ring_enter_by`; on a word: `os.futex_wait_by`, the spins, the threads' locks) is one typed
/// call, told once however many times it looks. It has no method here: a simulator models it in
/// its own part, and it asks [`admits_real`](Self::admits_real) before it waits for real. The
/// fork guard and the workers ask that only, and are told to nobody.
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
/// resource's `Drop` cannot carry it, so a release, and its `munmap` and `close`, name this
/// crate's line.
///
/// **What each typed call makes.** A typed call may make more raw calls than the one it is
/// named after, and a resource's drop releases it through `munmap`/`close`, told to `enter` and
/// `leave` under its release's name (`LibcMapping::drop`) as a call that must run: [`RAW_CALLS`]
/// lists, for every catalogue entry and every release, the methods it may call, so a simulator
/// can check it overrides each one it must.
///
/// **Drops in another process.** Every handle whose drop tells its kernel remembers the process
/// that made it (a descriptor, a mapping, a shared region, a poller, a thread's handle, a ring,
/// a child). Dropped in any other process, which is a forked child of the maker, it tells no
/// kernel: no `enter`, no `leave`, no [`leak`](Self::leak), and no raw call of this trait's. A
/// descriptor, a mapping, a region, a poller and a thread's handle release the child's copy
/// straight through the system (`close`, `munmap`); a ring and a child are left as they are,
/// since what they hold is the maker's to finish. A kernel's own state in a forked child may be
/// half-written (a lock another thread held at the fork), and the parent's handles are the
/// parent's to account for. A handle the child makes itself tells its kernel as in any process.
///
/// A call that is entered and not refused is left exactly once. When its body panics (a count
/// beyond its buffer, or a closure of the program's that runs inside the call), it is left
/// through [`leave_unwound`](Self::leave_unwound) as the panic passes.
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
/// - **Own descriptors:** every `OwnedFd` answered, by every row that answers one (`eventfd2`,
///   `epoll_create1`, `io_uring_setup`, `openat`, `memfd_create`, `memfd_secret`, `dup`, `dup_cloexec`,
///   `pidfd_open`, `pidfd_spawn`, `pipe2`, `socket`, `socketpair`, `accept4`, `recv_fds`, `recv_fds_into`,
///   `shm_open`, `phc_open`, among them), is a descriptor nothing else owns, and `close` closes
///   only the descriptor it is given.
/// - **True facts:** `fstat` and `fstatfs` describe the descriptor they are given (a region is
///   mapped at `fstat`'s size; a hugetlbfs file's page is `fstatfs`'s block size), `ftruncate`
///   sets the size it is given, and `default_huge_page` is the size a `MAP_HUGETLB` mapping is
///   made in.
/// - **Lookups:** `gai_cancel` answering `Ok(true)` cancelled the lookup, so glibc holds no
///   pointer into it. No other answer of the resolver rows is trusted: a lookup is freed once
///   glibc's own status says it has ended, whatever `getaddrinfo_a` or `gai_suspend` answered.
/// - **A clock:** `phc_open` answering `Ok` names a PTP hardware clock, whose `PTP_SYS_OFFSET`
///   requests write only the structure they are given.
/// - **Ring geometry:** `io_uring_setup` answering `Ok` made a ring whose queues hold the entries
///   `params` answers, laid out at the offsets it answers inside the regions `mmap` maps of the
///   descriptor at `IORING_OFF_SQ_RING` and `IORING_OFF_SQES`, and the kernel reads and writes
///   those regions only as `io_uring` does: entries it reads up to the tail the ring published,
///   completions it writes past the head the ring released.
/// - **XDP rings:** `xdp_ring_size` answering `Ok` made a ring of the entries asked for, laid
///   out at the offsets `getsockopt` of `XDP_MMAP_OFFSETS` answers inside the region `mmap` maps
///   of the descriptor at that ring's offset, and after `xdp_umem_reg` and `xdp_bind` answer
///   `Ok` the kernel reads and writes those regions and the registered memory only as `AF_XDP`
///   does: it writes an rx or completion entry before it publishes it, never one the program
///   has not released, and each names only a chunk the program gave it, which it leaves alone
///   from then on.
/// - **Ring memory:** `io_uring_register_memory` answering `Ok` hands the kernel the range it
///   names, which it then writes or reads only for an operation the ring submitted that names
///   it (a registered buffer's index, a receive pool's group), and `io_uring_register` giving a
///   buffer ring up answering `Ok` means the kernel reads it no more. A range is not written
///   once no operation naming it is in flight.
/// - **Ring completions:** every completion the kernel posts carries the `user_data` of an
///   operation the ring submitted and that has not finally completed (a multishot completes
///   finally once, without `IORING_CQE_F_MORE`), and a completion carrying
///   `IORING_CQE_F_BUFFER` names a buffer of the receive pool its operation picked from. The
///   ring trusts both: it hands a slot back to the program when its operation completes. The
///   ring's scratch, the memory an entry names for the kernel (a peer's address, a timeout's
///   time, a message's header), the kernel only reads, but for a message receive's header,
///   address and control buffer, which it writes within the lengths the header gives; it
///   neither reads nor writes any of it after the operation finally completes. A message
///   receive's `SCM_RIGHTS` entries are descriptors the kernel installed for that receive,
///   which nothing else owns: the ring closes each.
/// - **NVMe facts:** `nvme_ns_id` answers the namespace id of the namespace device it is given,
///   and `nvme_identify` writes at most the 4096-byte page it reads, and answers that namespace's
///   own Identify page. A ring's NVMe read or write sizes its command from the block size the
///   page names: an answer that named a smaller one would let the device write past a slot.
///   The page is read when the namespace is, so a namespace formatted again afterwards is
///   outside this promise until it is read again.
/// - **As Linux:** `clone_vm` and `waitpid_wall` behave as Linux's, and `exit` does not return.
/// - **Actions:** `sigaction` installs only the action it is given, and answers the action that
///   was installed. `Signals` installs its own handler through it, and a subscription relies on
///   the handler staying: an answer that names its handler when another is installed would let
///   a delivery end the program while it is subscribed.
///
/// An implementation that forwards each call to [`Linux`] (or to the method's default), and
/// refuses with an `Err` instead of making the call, keeps all of these: a refusal has no effect
/// to trust. Counts (`getrandom`, `sendto`, `recvfrom`, `send_fds`, `recv_fds`, `recv_fds_into`, `getsockopt`,
/// `process_madvise`) need no promise:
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
/// use worldports::{MapFlags, Prot, Reach, prelude::*};
/// use worldports_host::{Host, Kernel, RawCall, SiteObserver, SystemClock, TypedCall};
///
/// /// Refuses the second `os.munmap` with `ENOMEM`.
/// #[derive(Clone, Default)]
/// struct SecondUnmapFails(Arc<AtomicU32>);
///
/// impl SiteObserver for SecondUnmapFails {}
/// // SAFETY: every call is the real one; `enter` only refuses.
/// unsafe impl Kernel for SecondUnmapFails {
///     const REACH: Reach = Reach::REAL;
///     fn admits_real(&self, _: RawCall) -> bool {
///         true
///     }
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
/// let kept = w.os().munmap(map, 0..4096).map_err(|r| r.error)?.tail.expect("the second page");
/// let refused = w.os().munmap(kept, 0..4096).unwrap_err();
/// assert_eq!(refused.error.raw_os_error(), Some(libc::ENOMEM)); // refused, with no effect:
/// assert_eq!(refused.value.len(), 4096); // the page is given back, still mapped
/// # Ok::<(), io::Error>(())
/// ```
#[expect(clippy::missing_errors_doc, reason = "each call's errors are the Linux call's, stated once above")]
pub unsafe trait Kernel: SiteObserver + Clone + Send + Sync + 'static {
    /// Returns whether the real `call` may run: a method's default body, and each wait of the typed
    /// parts, asks before making it. Required: a kernel that does not decide does not compile.
    /// [`Linux`]: `true`; a wrapper delegates to the kernel it wraps.
    fn admits_real(&self, call: RawCall) -> bool;
    /// Whether a call through this kernel reaches a real device's cache: [`Reach::REAL`], or the
    /// kernel's own claim of "simulated", which promises that it also refuses
    /// [`RawCall::StdFile`]. Required. [`Linux`]: real; a wrapper states its own claim, or
    /// `REAL` over a real kernel.
    const REACH: Reach;
    /// Returns the oldest kernel this one runs on: [`KernelVersion::REQUIRED`] (7.0) unless a
    /// device's kernel says otherwise ([`DeviceLinux`](crate::DeviceLinux)). A call that needs a
    /// newer kernel compares against it, and answers `Unsupported` carrying
    /// [`BelowFloor`](worldports::BelowFloor), or takes its stated fallback.
    #[inline(always)]
    fn floor(&self) -> KernelVersion {
        KernelVersion::REQUIRED
    }
    /// Called by a typed call before its first raw call. An `Err` is that call's answer, and the
    /// call has no effect. A call that must run ([`TypedCall::must_run`]: a resource's release,
    /// `processes.exit`) is made whatever is answered. [`Linux`]: nothing.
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
    /// `enter` refused the call, nor when the call unwinds, which
    /// [`leave_unwound`](Self::leave_unwound) is told. [`Linux`]: nothing.
    #[inline(always)]
    #[track_caller]
    fn leave(&self, call: &TypedCall<'_>, outcome: Result<(), &io::Error>) {
        let _ = (call, outcome);
    }
    /// Called in place of [`leave`](Self::leave) when a typed call unwinds: its body panicked, or
    /// a closure of the program's that runs inside it did (a spin's predicate). A call that
    /// cannot fail is also left this way when it was entered and then not made, because the
    /// kernel does not admit the real call under it: "unwound" does not say the call ran. It
    /// must not panic: the thread is unwinding. A kernel that wraps another forwards it. [`Linux`]:
    /// nothing.
    #[inline(always)]
    fn leave_unwound(&self, call: &TypedCall<'_>) {
        let _ = call;
    }
    /// Called when a resource made over this kernel is kept for the rest of the process
    /// (`Leak::leak`), before it is forgotten, and when the program reports one the world did not
    /// make (`Os::report_leak`). It may be called from a drop. [`Linux`]: nothing.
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
    /// `fork_worker_by` answers `Unavailable`. [`Linux`]: `Some(Linux)`.
    #[inline(always)]
    #[must_use]
    fn for_worker() -> Option<Self> {
        None
    }

    memory_rows!();
    process_rows!();
    device_rows!();
    net_rows!();
    fact_rows!();
    file_rows!();
    spawn_rows!();
    signal_rows!();
    ring_rows!();
    sharing_rows!();
    vfio_rows!();
}
