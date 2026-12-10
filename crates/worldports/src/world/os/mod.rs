//! The system-call part: `Os`, its resources and its values.
//!
//! `Os` covers every kernel object other than file contents. A world over the real kernel makes
//! the raw call; a simulator passes to the kernel a call whose effect is on the caller's own
//! memory, descriptors or threads, and answers from its model a call whose answer depends on the
//! machine.

mod advice;
mod clone;
mod cpu;
mod descriptor_calls;
mod device;
mod device_calls;
mod fallible;
mod ids;
mod memory_calls;
mod poll;
mod process_calls;
mod resource;
mod status;
mod types;
mod wait_calls;

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    num::{NonZeroU64, NonZeroUsize},
    ops::Range,
    sync::atomic::{AtomicU32, AtomicU64},
};
use std::{io, vec, vec::Vec};

pub use self::advice::{Advice, DiscardAdvice, ProcessAdvice};
pub use self::clone::CloneVm;
pub use self::cpu::{Arch, CpuFeature, CpuFeatures, ForeignFeature, UnknownFeature};
use self::descriptor_calls::descriptor_calls;
pub use self::device::{IoasMapFlags, IommuOption, IovaRanges, PageCategories, PageRegion, PageScan, PageScanReport};
use self::device_calls::device_calls;
pub(crate) use self::fallible::{fallible, unsupported};
pub use self::ids::{ExitStatus, Pgid, Pid, Tid};
use self::memory_calls::memory_calls;
pub use self::poll::{Event, Interest, PollEntry, Readiness, Token, WaitEnd};
use self::process_calls::process_calls;
pub use self::resource::{Fd, FdsTruncated, Mapping};
pub use self::status::{AccessMode, EventfdFlags, StatusFlag, StatusFlags};
pub use self::types::{
    Cap, CapSet, CpuSet, GetrandomFlags, MapFlags, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, Prot, Pthread, Rlimit, RlimitResource,
    SchedPolicy, Seals, Signal, ThreadMemPolicy, ThreadStack, Uname, Unmapped, Watched,
};
use self::wait_calls::wait_calls;
use super::{AsDescriptor, Descriptors, ForkGuard, HandBackError, Leak, Worker, WorkerError, WorkerMain};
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
    /// A process descriptor (a pidfd), from [`Os::pidfd_open`]: polled for its process's end.
    type Pidfd: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A poller, from [`Os::poller_create`]: a descriptor whose interest list says which
    /// descriptors to report, each by the caller's [`Token`].
    type Poller: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// What a long-lived object keeps to know it is in a forked child: [`Os::fork_guard`].
    type ForkGuard: ForkGuard;
    /// A process started by [`Os::fork_worker`]; its descriptor (a pidfd, on Linux) can be
    /// polled for the worker's end.
    type Worker: Worker + AsDescriptor<Self>;

    memory_calls!();
    descriptor_calls!();
    process_calls!();
    wait_calls!();
    device_calls!();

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
