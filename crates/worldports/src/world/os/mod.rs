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
mod dma_buf;
mod fallible;
mod identity;
mod ids;
mod kind;
mod memory_calls;
mod mmio_calls;
mod poll;
mod process_calls;
mod register;
mod resource;
mod ring_calls;
mod sharing_calls;
mod signal;
mod status;
mod sync_file;
mod syncobj;
mod types;
mod udmabuf;
mod vfio;
mod vfio_calls;
mod vma;
mod wait_calls;
mod zcrx_calls;

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    fmt,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    ops::Range,
    ptr::NonNull,
    sync::atomic::{AtomicU32, AtomicU64},
};
use std::{
    io,
    os::fd::{FromRawFd, OwnedFd, RawFd},
    path::Path,
    vec,
    vec::Vec,
};

pub use self::advice::{Advice, DiscardAdvice, ProcessAdvice};
pub use self::clone::CloneVm;
pub use self::cpu::{Arch, CpuFeature, CpuFeatures, ForeignFeature, UnknownFeature};
use self::descriptor_calls::descriptor_calls;
pub use self::device::{IoasMapFlags, IommuOption, IovaRanges, PageCategories, PageRegion, PageScan, PageScanReport, VfioDmaFlags};
use self::device_calls::device_calls;
pub use self::dma_buf::{DmaBuf, OpaqueFd, Unlabelled};
pub(crate) use self::fallible::{fallible, unsupported};
pub use self::identity::{Pins, ProcessIdentity};
pub use self::ids::{ExitStatus, Pgid, Pid, Tid};
pub use self::kind::DescriptorKind;
use self::memory_calls::memory_calls;
use self::mmio_calls::mmio_calls;
pub use self::poll::{Event, Interest, PollEntry, Readiness, Token, WaitEnd};
use self::process_calls::process_calls;
pub use self::register::{Register, RegisterWord};
pub use self::resource::{Fd, FdsTruncated, Mapped, Mapping};
use self::ring_calls::ring_calls;
use self::sharing_calls::sharing_calls;
pub use self::signal::{Signal, UnknownSignal};
pub use self::status::{AccessMode, EventfdFlags, StatusFlag, StatusFlags};
pub use self::sync_file::{CpuAccess, DmaBufInfo, SyncAccess, SyncFile, SyncFileInfo};
pub use self::syncobj::Syncobj;
pub use self::types::{
    Cap, CapSet, CpuSet, GetrandomFlags, MapFlags, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, Prot, Pthread, Rlimit, RlimitResource,
    SchedPolicy, Seals, ThreadMemPolicy, ThreadStack, Uname, Unmapped, Watched,
};
pub use self::udmabuf::{UdmabufLimits, UdmabufRefusal};
pub use self::vfio::{DeviceRegion, DflIrq, DflPortInfo, RegionFlags, VfioDeviceFlags, VfioDeviceInfo, VfioIrqFlags, VfioIrqInfo};
use self::vfio_calls::vfio_calls;
pub use self::vma::Vma;
use self::wait_calls::wait_calls;
use self::zcrx_calls::zcrx_calls;
use super::{
    AnyThread, AsDescriptor, BufferIndex, BufferRelease, Cns, Completion, Descriptors, FixedFile, ForkGuard, Group, HandBackError, IdentifyPage, Leak, NvmeNamespace, Polled, RingConfig, RingIssuer,
    RingOp, RingStats, SingleIssuer, Slot, ZcrxBuf, ZcrxConfig, ZcrxQueue,
};
use crate::{Timestamp, WallClockId, WallTime};

/// Kernel objects other than file contents: mappings, memory policy, descriptors, processes'
/// identities, limits, scheduling, waits, the two drivers (a poller and a completion ring) and
/// devices.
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
    type Mapping: Mapped;
    /// A descriptor this part made: closed when dropped.
    type Fd: Fd + AsDescriptor<Self>;
    /// A process descriptor (a pidfd), from [`Os::pidfd_open`]: polled for its process's end.
    type Pidfd: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A poller, from [`Os::poller_create`]: a descriptor whose interest list says which
    /// descriptors to report, each by the caller's [`Token`].
    type Poller: AsDescriptor<Self> + Leak + Send + Sync + 'static;
    /// A completion ring of issuer `I`, from [`Os::ring_setup`] ([`AnyThread`](crate::AnyThread)),
    /// [`Os::ring_setup_single_issuer`] ([`SingleIssuer`](crate::SingleIssuer)) or
    /// [`Os::ring_setup_polled`] ([`Polled`](crate::Polled)): inert, every call on it a method of
    /// `Os` taking it. It owns its slots' memory and its fixed-file table,
    /// and its drop waits for the kernel to finish with every slot before it unmaps them.
    ///
    /// A world's ring is `Send` and `Sync` unless it is a single-issuer one, which its maker's
    /// thread keeps ([`World::Os`](crate::World::Os) asks it of the others).
    type Ring<I: RingIssuer>: AsDescriptor<Self> + Leak + 'static;
    /// One completion of a ring, lent by [`Os::ring_next`]: it borrows the ring until dropped.
    type Completion<'r, I: RingIssuer>: Completion<I>
    where
        Self: 'r;
    /// What a long-lived object keeps to know it is in a forked child: [`Os::fork_guard`].
    type ForkGuard: ForkGuard;

    memory_calls!();
    descriptor_calls!();
    process_calls!();
    wait_calls!();
    device_calls!();
    vfio_calls!();
    mmio_calls!();
    ring_calls!();
    zcrx_calls!();
    sharing_calls!();

    // ------------------------------------------------------------------ fork detection

    /// Returns a guard dated to this process (to this world, in a simulator): a long-lived object
    /// keeps it from construction and checks it before using what it owns.
    fn fork_guard(&self) -> Self::ForkGuard;
}
