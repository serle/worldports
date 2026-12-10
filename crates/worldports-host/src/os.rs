//! `Host`'s system calls, `LibcOs`: each typed call over a `Kernel`, announced to it, and its
//! resources.

#[macro_use]
mod typed;
mod calls;
mod owned;
mod poller;
mod process;
mod resource;
mod ring;
mod waits;

use core::{
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    fmt,
    num::{NonZeroU64, NonZeroUsize},
    ops::Range,
    sync::atomic::{self, AtomicU32, AtomicU64},
};
use std::{
    io,
    os::fd::{AsFd, RawFd},
    vec::Vec,
};

pub(crate) use self::calls::counted;
use self::calls::{MADV_COLLAPSE, MADV_GUARD_INSTALL, MADV_POPULATE_READ, MADV_POPULATE_WRITE, run_of, stack_of, vec_of};
use self::process::process_impl;
pub(crate) use self::resource::{IOV_MAX, fixed_survivors, inside, runs};
pub use self::resource::{LibcFd, LibcMapping, LibcPidfd};
use self::typed::Outcome;
use self::waits::wait_impl;
use crate::{EpollCtl, Fcntl, HostForkGuard, Kernel, Linux, Prctl, SystemClock, TypedCall, linux::os as raw};
use worldports::CpuFeatures;
use worldports::{
    Advice, AsDescriptor, Call, CapSet, Clock, CloneVm, CpuSet, DiscardAdvice, Event, EventfdFlags, ExitStatus, FixedFile, Group, HandBackError, Interest, IoasMapFlags, IommuOption, IovaRanges,
    MapFlags, Mapping, MbindFlags, MemPolicy, MemPolicyFlags, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, Os, PageScan, PageScanReport, Pgid, Pid, PollEntry, ProcessAdvice, Prot,
    Pthread, RingConfig, RingStats, Rlimit, RlimitResource, SchedPolicy, Seals, Signal, Slot, StatusFlag, StatusFlags, ThreadMemPolicy, ThreadStack, Tid, Timestamp, Token, Uname, Unmapped, WaitEnd,
    WallClockId, WallTime, Watched, os_calls,
};

pub use self::owned::{IntoOwnedFd, IntoOwnedFdError};
pub use self::poller::LibcPoller;
pub use self::ring::LibcRing;

/// [`Host`](struct@crate::Host)'s system calls: each typed call over kernel `K` ([`Linux`] by
/// default), with the world's clock, on which a wait's deadline is read.
///
/// **Over a kernel.** Each call tells `K` it is starting ([`Kernel::enter`], with its catalogue
/// entry, `os.munmap`) before its first kernel call and how it ended ([`Kernel::leave`]) after
/// its last, and makes every kernel call through `K`; the resources it returns hold `K` and are
/// released through it. On [`Linux`] the announcements are empty and every call is the raw call,
/// inlined. The waits (`futex_wait_by`, `poll`, `poll_by`, the spins) are no kernel method: each
/// asks [`Kernel::admits_real`] first and waits for real only if it is admitted. `futex_wake`,
/// the fork guard and `fork_worker` go to the system directly.
///
/// **Deadlines.** A deadline is a [`Timestamp`] on the world's clock: the time left until it is
/// computed on the clock, then waited in real time. On a [`ManualClock`](crate::ManualClock) set
/// in 2030, a deadline 100 ms ahead waits 100 ms.
///
/// Zero-sized over [`SystemClock`] and [`Linux`].
#[derive(Clone, Copy)]
pub struct LibcOs<C: Clock = SystemClock, K: Kernel = Linux> {
    clock: C,
    kernel: K,
}

const _: () = assert!(size_of::<LibcOs>() == 0, "`LibcOs` is zero-sized over the system clock and Linux");

impl<C: Clock> LibcOs<C> {
    /// Returns the system calls on [`Linux`] reading deadlines on `clock`: what `parts!` builds
    /// from the world's clock.
    #[inline]
    #[must_use]
    pub const fn reading(clock: C) -> Self {
        Self { clock, kernel: Linux }
    }

    /// Returns the close-on-exec flag word of descriptor number `fd`, which the caller may not
    /// own (`fcntl(F_GETFD)`): a check that a number is open, for code that holds a number only.
    ///
    /// # Errors
    ///
    /// As `fcntl(2)`: `EBADF` when `fd` is not open.
    #[inline]
    pub fn fcntl_getfd_number(&self, fd: RawFd) -> io::Result<i32> {
        raw::fcntl_getfd_number(fd)
    }

    /// Compares the open file descriptions behind `a` and descriptor number `b`
    /// (`kcmp(KCMP_FILE)`).
    ///
    /// # Errors
    ///
    /// As `kcmp(2)`: `EBADF` when `b` is not open.
    #[inline]
    pub fn kcmp_file_number(&self, a: &impl AsFd, b: RawFd) -> io::Result<Ordering> {
        raw::kcmp_file_number(a.as_fd(), b)
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// Returns the system calls over `kernel`, reading deadlines on `clock`.
    ///
    /// ```
    /// use worldports_host::{LibcOs, Linux, ManualClock, parts};
    ///
    /// let clock = ManualClock::at("2026-12-09T14:30:00Z");
    /// let w = parts! { clock: clock.clone(), os: LibcOs::with_kernel(clock, Linux), sites: Linux };
    /// # let _ = w;
    /// ```
    #[inline]
    #[must_use]
    pub const fn with_kernel(clock: C, kernel: K) -> Self {
        Self { clock, kernel }
    }

    /// Returns the clock this part reads deadlines on.
    #[inline]
    #[must_use]
    pub const fn clock(&self) -> &C {
        &self.clock
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }
}

impl<C: Clock + Default, K: Kernel + Default> Default for LibcOs<C, K> {
    #[inline]
    fn default() -> Self {
        Self::with_kernel(C::default(), K::default())
    }
}

impl<C: Clock, K: Kernel> fmt::Debug for LibcOs<C, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcOs")
    }
}

impl<C: Clock, K: Kernel> Os for LibcOs<C, K> {
    type Mapping = LibcMapping<K>;
    type Fd = LibcFd<K>;
    type Pidfd = LibcPidfd<K>;
    type Poller = LibcPoller<K>;
    type Ring = LibcRing<K>;
    type ForkGuard = HostForkGuard;

    /// Returns a guard dated to this process: [`HostForkGuard::new`], which panics on the first
    /// guard of a process when the kernel refuses its token's page.
    #[inline]
    fn fork_guard(&self) -> HostForkGuard {
        HostForkGuard::new()
    }

    #[track_caller]
    fn poller_create(&self) -> io::Result<LibcPoller<K>> {
        typed!(self, PollerCreate, (""), self.poller_made())
    }
    #[track_caller]
    fn poller_add(&self, p: &LibcPoller<K>, fd: &(impl AsDescriptor<Self> + ?Sized), interest: Interest, token: Token) -> io::Result<()> {
        typed!(
            self,
            PollerAdd,
            ("{p:?} {} {interest:?} {token:?}", fd.as_descriptor()),
            self.poller_changed(p, EpollCtl::Add, fd, interest, token)
        )
    }
    #[track_caller]
    fn poller_modify(&self, p: &LibcPoller<K>, fd: &(impl AsDescriptor<Self> + ?Sized), interest: Interest, token: Token) -> io::Result<()> {
        typed!(
            self,
            PollerModify,
            ("{p:?} {} {interest:?} {token:?}", fd.as_descriptor()),
            self.poller_changed(p, EpollCtl::Modify, fd, interest, token)
        )
    }
    #[track_caller]
    fn poller_delete(&self, p: &LibcPoller<K>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<()> {
        typed!(
            self,
            PollerDelete,
            ("{p:?} {}", fd.as_descriptor()),
            self.poller_changed(p, EpollCtl::Delete, fd, Interest::empty(), Token(0))
        )
    }

    #[track_caller]
    fn ring_setup(&self, cfg: RingConfig) -> io::Result<LibcRing<K>> {
        typed!(self, RingSetup, ("{cfg:?}"), self.ring_made(&cfg))
    }
    #[track_caller]
    fn ring_register(&self, ring: &mut LibcRing<K>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile> {
        typed!(self, RingRegister, ("{}", fd.as_descriptor()), self.ring_registered(ring, fd))
    }
    #[track_caller]
    fn ring_unregister(&self, ring: &mut LibcRing<K>, file: FixedFile) -> Result<(), HandBackError<FixedFile>> {
        let named = ring.identity.read_fixed_file(&file).ok();
        typed!(@given self, RingUnregister, file, ("{named:?}"), self.ring_unregistered(ring, file))
    }
    #[inline]
    #[track_caller]
    fn ring_recv_group(&self, ring: &LibcRing<K>) -> io::Result<Group> {
        typed!(self, RingRecvGroup, ("{ring:?}"), Self::ring_group(ring))
    }
    #[track_caller]
    fn ring_new_recv_group(&self, ring: &mut LibcRing<K>, slots: u32) -> io::Result<Group> {
        typed!(self, RingNewRecvGroup, ("{slots} slots"), self.ring_grouped(ring, slots))
    }
    #[inline]
    #[track_caller]
    fn ring_take_slot(&self, ring: &mut LibcRing<K>) -> io::Result<Option<Slot>> {
        typed!(self, RingTakeSlot, (""), Self::ring_lent(ring))
    }
    #[inline]
    #[track_caller]
    fn ring_fill(&self, ring: &mut LibcRing<K>, slot: &mut Slot, bytes: &[u8]) -> io::Result<usize> {
        typed!(self, RingFill, ("{slot:?} {} bytes", bytes.len()), Self::ring_filled(ring, slot, 0, bytes, false))
    }
    #[inline]
    #[track_caller]
    fn ring_fill_at(&self, ring: &mut LibcRing<K>, slot: &mut Slot, at: usize, bytes: &[u8]) -> io::Result<usize> {
        typed!(self, RingFillAt, ("{slot:?} {at} {} bytes", bytes.len()), Self::ring_filled(ring, slot, at, bytes, true))
    }
    #[inline]
    #[track_caller]
    fn ring_set_len(&self, ring: &mut LibcRing<K>, slot: &mut Slot, len: usize) -> io::Result<()> {
        typed!(self, RingSetLen, ("{slot:?} {len}"), Self::ring_len_set(ring, slot, len))
    }
    #[inline]
    #[track_caller]
    fn ring_slot_bytes_mut<'r>(&self, ring: &'r mut LibcRing<K>, slot: &Slot) -> io::Result<&'r mut [u8]> {
        typed!(self, RingSlotBytesMut, ("{slot:?}"), Self::ring_bytes(ring, slot))
    }
    #[inline]
    #[track_caller]
    fn ring_give_back(&self, ring: &mut LibcRing<K>, slot: Slot) -> Result<(), HandBackError<Slot>> {
        let named = ring.identity.read_slot(&slot).ok();
        typed!(@given self, RingGiveBack, slot, ("{named:?}"), Self::ring_given_back(ring, slot))
    }
    #[inline]
    #[track_caller]
    fn ring_stats(&self, ring: &LibcRing<K>) -> io::Result<RingStats> {
        typed!(self, RingStats, (""), Self::ring_counted(ring))
    }

    wait_impl!();
    process_impl!();

    #[inline]
    #[track_caller]
    fn mmap_anon(&self, len: usize, prot: Prot, flags: MapFlags) -> io::Result<LibcMapping<K>> {
        typed!(self, MmapAnon, ("{len:#x} {prot:?} {flags:?}"), self.mmap_anon_body(len, prot, flags))
    }
    #[inline]
    #[track_caller]
    fn mmap_anon_at(&self, addr: usize, len: usize, prot: Prot, flags: MapFlags) -> io::Result<LibcMapping<K>> {
        typed!(self, MmapAnonAt, ("{addr:#x} {len:#x} {prot:?} {flags:?}"), self.mmap_anon_at_body(addr, len, prot, flags))
    }
    #[inline]
    #[track_caller]
    fn mmap_file(&self, fd: &impl AsDescriptor<Self>, offset: u64, len: usize, prot: Prot, flags: MapFlags) -> io::Result<LibcMapping<K>> {
        typed!(
            self,
            MmapFile,
            ("{} {offset:#x} {len:#x} {prot:?} {flags:?}", fd.as_descriptor()),
            self.mmap_file_body(fd, offset, len, prot, flags)
        )
    }
    #[inline]
    #[track_caller]
    fn munmap(&self, map: LibcMapping<K>, range: Range<usize>) -> Result<Unmapped<LibcMapping<K>>, HandBackError<LibcMapping<K>>> {
        let (at, (start, end)) = (map.as_ptr(), (range.start, range.end));
        typed!(@given self, Munmap, map, ("{at:p} {start:#x}..{end:#x}"), self.munmap_body(map, range))
    }
    #[inline]
    #[track_caller]
    fn munmap_adjacent(&self, maps: Vec<LibcMapping<K>>) -> Result<(), HandBackError<Vec<LibcMapping<K>>>> {
        let (at, n) = (maps.first().map(Mapping::as_ptr), maps.len());
        typed!(@given self, MunmapAdjacent, maps, ("{at:?} {n} mappings"), self.munmap_adjacent_body(maps))
    }
    #[inline]
    #[track_caller]
    fn mmap_fixed(
        &self,
        reservation: LibcMapping<K>,
        range: Range<usize>,
        fd: &impl AsDescriptor<Self>,
        offset: u64,
        prot: Prot,
        flags: MapFlags,
    ) -> Result<LibcMapping<K>, HandBackError<Vec<LibcMapping<K>>>> {
        let (at, (start, end)) = (reservation.as_ptr(), (range.start, range.end));
        typed!(@given self, MmapFixed, vec_of(reservation), ("{at:p} {start:#x}..{end:#x} {} {offset:#x} {prot:?} {flags:?}", fd.as_descriptor()), self.mmap_fixed_body(reservation, range, fd, offset, prot, flags))
    }
    #[inline]
    #[track_caller]
    fn mprotect(&self, map: &LibcMapping<K>, range: Range<usize>, prot: Prot) -> io::Result<()> {
        typed!(self, Mprotect, ("{map:?} {range:?} {prot:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            // SAFETY: `range` is inside `map`'s run (checked by `run_of`), which `map` owns, and
            // the change reaches no further (`Kernel`'s *In range*); a mapping is raw memory,
            // reached only through pointers, so no Rust reference points into it.
            unsafe { self.kernel.mprotect(p, n, prot) }
        })
    }
    #[inline]
    #[track_caller]
    fn msync(&self, map: &LibcMapping<K>, range: Range<usize>, flags: MsyncFlags) -> io::Result<()> {
        typed!(self, Msync, ("{map:?} {range:?} {flags:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.msync(p, n, flags)
        })
    }
    #[inline]
    #[track_caller]
    fn mseal(&self, map: &LibcMapping<K>, range: Range<usize>) -> io::Result<()> {
        typed!(self, Mseal, ("{map:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.mseal(p, n)
        })
    }
    #[inline]
    #[track_caller]
    fn madvise(&self, map: &LibcMapping<K>, range: Range<usize>, advice: Advice) -> io::Result<()> {
        typed!(self, Madvise, ("{map:?} {range:?} {advice:?}"), self.advise(map, &range, advice.bits()))
    }
    #[inline]
    #[track_caller]
    fn madvise_populate(&self, map: &LibcMapping<K>, range: Range<usize>, write: bool) -> io::Result<()> {
        let advice = if write { MADV_POPULATE_WRITE } else { MADV_POPULATE_READ };
        typed!(self, MadvisePopulate, ("{map:?} {range:?} write={write}"), self.advise(map, &range, advice))
    }
    #[inline]
    #[track_caller]
    fn madvise_hugepage(&self, map: &LibcMapping<K>, range: Range<usize>, huge: bool) -> io::Result<()> {
        let advice = if huge { libc::MADV_HUGEPAGE } else { libc::MADV_NOHUGEPAGE };
        typed!(self, MadviseHugepage, ("{map:?} {range:?} huge={huge}"), self.advise(map, &range, advice))
    }
    #[inline]
    #[track_caller]
    fn madvise_collapse(&self, map: &LibcMapping<K>, range: Range<usize>) -> io::Result<()> {
        typed!(self, MadviseCollapse, ("{map:?} {range:?}"), self.advise(map, &range, MADV_COLLAPSE))
    }
    #[inline]
    #[track_caller]
    fn madvise_guard_install(&self, map: &LibcMapping<K>, range: Range<usize>) -> io::Result<()> {
        typed!(self, MadviseGuardInstall, ("{map:?} {range:?}"), self.advise(map, &range, MADV_GUARD_INSTALL))
    }
    #[inline]
    #[track_caller]
    fn process_madvise(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: ProcessAdvice) -> io::Result<usize> {
        typed!(
            self,
            ProcessMadvise,
            ("{} {} ranges {advice:?}", pidfd.as_descriptor(), ranges.len()),
            self.process_madvise_body(pidfd, ranges, advice.bits(), false)
        )
    }
    #[inline]
    #[track_caller]
    unsafe fn process_madvise_discard(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: DiscardAdvice) -> io::Result<usize> {
        typed!(
            self,
            ProcessMadviseDiscard,
            ("{} {} ranges {advice:?}", pidfd.as_descriptor(), ranges.len()),
            self.process_madvise_body(pidfd, ranges, advice.bits(), true)
        )
    }
    #[inline]
    #[track_caller]
    fn mincore(&self, map: &LibcMapping<K>, range: Range<usize>, out: &mut [u8]) -> io::Result<()> {
        typed!(self, Mincore, ("{map:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.mincore(p, n, out)
        })
    }
    #[inline]
    #[track_caller]
    fn pagemap_scan(&self, map: &LibcMapping<K>, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
        let base = map.as_ptr().addr();
        typed!(self, PagemapScan, ("{map:?} {range:?}"), 'call: {
            ok!('call, inside(&range, map.len()));
            self.kernel.pagemap_scan(base, range.clone(), scan)
        })
    }
    #[inline]
    #[track_caller]
    fn pagemap_scan_addresses(&self, addresses: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
        typed!(self, PagemapScanAddresses, ("{addresses:#x?}"), self.kernel.pagemap_scan(0, addresses.clone(), scan))
    }
    #[inline]
    #[track_caller]
    fn mlock(&self, map: &LibcMapping<K>, range: Range<usize>) -> io::Result<()> {
        typed!(self, Mlock, ("{map:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.mlock(p, n)
        })
    }
    #[inline]
    #[track_caller]
    fn mlock2(&self, map: &LibcMapping<K>, range: Range<usize>, on_fault: bool) -> io::Result<()> {
        typed!(self, Mlock2, ("{map:?} {range:?} on_fault={on_fault}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.mlock2(p, n, on_fault)
        })
    }
    #[inline]
    #[track_caller]
    fn munlock(&self, map: &LibcMapping<K>, range: Range<usize>) -> io::Result<()> {
        typed!(self, Munlock, ("{map:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.munlock(p, n)
        })
    }
    #[inline]
    #[track_caller]
    fn mlock_stack(&self, stack: &ThreadStack, range: Range<usize>) -> io::Result<()> {
        typed!(self, MlockStack, ("{stack:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, stack_of(stack, &range));
            self.kernel.mlock(p, n)
        })
    }
    #[inline]
    #[track_caller]
    fn munlock_stack(&self, stack: &ThreadStack, range: Range<usize>) -> io::Result<()> {
        typed!(self, MunlockStack, ("{stack:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, stack_of(stack, &range));
            self.kernel.munlock(p, n)
        })
    }
    #[inline]
    #[track_caller]
    fn mincore_stack(&self, stack: &ThreadStack, range: Range<usize>, out: &mut [u8]) -> io::Result<()> {
        typed!(self, MincoreStack, ("{stack:?} {range:?}"), 'call: {
            let (p, n) = ok!('call, stack_of(stack, &range));
            self.kernel.mincore(p, n, out)
        })
    }
    #[inline]
    #[track_caller]
    fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()> {
        typed!(self, Mlockall, ("{flags:?}"), self.kernel.mlockall(flags))
    }
    #[inline]
    #[track_caller]
    fn munlockall(&self) -> io::Result<()> {
        typed!(self, Munlockall, (""), self.kernel.munlockall())
    }
    #[inline]
    #[track_caller]
    fn mbind(&self, map: &LibcMapping<K>, range: Range<usize>, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()> {
        typed!(self, Mbind, ("{map:?} {range:?} {policy:?} {nodes:?} {flags:?}"), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            self.kernel.mbind(p, n, policy, nodes, flags)
        })
    }
    #[inline]
    #[track_caller]
    fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
        typed!(self, SetMempolicy, ("{policy:?} {flags:?} {nodes:?}"), self.kernel.set_mempolicy(policy, flags, nodes))
    }
    #[inline]
    #[track_caller]
    fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy> {
        typed!(self, GetMempolicy, (""), self.kernel.get_mempolicy())
    }
    #[inline]
    #[track_caller]
    fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()> {
        typed!(self, MovePages, ("{pid:?} {} pages {flags:?}", pages.len()), self.kernel.move_pages(pid, pages, nodes, status, flags))
    }
    #[inline]
    #[track_caller]
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<LibcFd<K>> {
        typed!(self, MemfdCreate, ("{name:?} {flags:?}"), self.kernel.memfd_create(name, flags).map(|fd| self.fd(fd)))
    }
    #[inline]
    #[track_caller]
    fn add_seals(&self, fd: &impl AsDescriptor<Self>, seals: Seals) -> io::Result<()> {
        typed!(self, AddSeals, ("{} {seals:?}", fd.as_descriptor()), 'call: {
            let fd = ok!('call, fd.as_descriptor().fd());
            self.kernel.fcntl(fd, Fcntl::AddSeals(seals)).map(drop)
        })
    }
    #[inline]
    #[track_caller]
    fn get_seals(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Seals> {
        typed!(self, GetSeals, ("{}", fd.as_descriptor()), 'call: {
            let fd = ok!('call, fd.as_descriptor().fd());
            self.kernel.fcntl(fd, Fcntl::GetSeals).map(Seals::from_bits_retain)
        })
    }
    #[inline]
    #[track_caller]
    fn memfd_secret(&self) -> io::Result<LibcFd<K>> {
        typed!(self, MemfdSecret, (""), self.kernel.memfd_secret().map(|fd| self.fd(fd)))
    }
    #[inline]
    #[track_caller]
    fn dup(&self, fd: &impl AsDescriptor<Self>) -> io::Result<LibcFd<K>> {
        typed!(self, Dup, ("{}", fd.as_descriptor()), 'call: {
            let fd = ok!('call, fd.as_descriptor().fd());
            self.kernel.dup(fd).map(|fd| self.fd(fd))
        })
    }
    #[inline]
    #[track_caller]
    fn dup_cloexec(&self, fd: &impl AsDescriptor<Self>) -> io::Result<LibcFd<K>> {
        typed!(self, DupCloexec, ("{}", fd.as_descriptor()), 'call: {
            let fd = ok!('call, fd.as_descriptor().fd());
            self.kernel.dup_cloexec(fd).map(|fd| self.fd(fd))
        })
    }
    #[inline]
    #[track_caller]
    fn fcntl_getfd(&self, fd: &impl AsDescriptor<Self>) -> io::Result<i32> {
        typed!(self, FcntlGetfd, ("{}", fd.as_descriptor()), 'call: {
            let fd = ok!('call, fd.as_descriptor().fd());
            self.kernel.fcntl(fd, Fcntl::GetFd)
        })
    }
    #[inline]
    #[track_caller]
    fn kcmp_file(&self, a: &impl AsDescriptor<Self>, b: &impl AsDescriptor<Self>) -> io::Result<Ordering> {
        typed!(self, KcmpFile, ("{} {}", a.as_descriptor(), b.as_descriptor()), 'call: {
            let a = ok!('call, a.as_descriptor().fd());
            let b = ok!('call, b.as_descriptor().fd());
            self.kernel.kcmp_file(a, b)
        })
    }
    #[inline]
    #[track_caller]
    fn clock_gettime(&self, clock: WallClockId) -> WallTime {
        typed!(@sure self, ClockGettime, ("{clock:?}"), self.kernel.clock_gettime(clock))
    }
    #[inline]
    #[track_caller]
    fn getpid(&self) -> Pid {
        typed!(@sure self, Getpid, (""), self.kernel.getpid())
    }
    #[inline]
    #[track_caller]
    fn getppid(&self) -> Pid {
        typed!(@sure self, Getppid, (""), self.kernel.getppid())
    }
    #[inline]
    #[track_caller]
    fn gettid(&self) -> Tid {
        typed!(@sure self, Gettid, (""), self.kernel.gettid())
    }
    #[inline]
    #[track_caller]
    fn pidfd_open(&self, pid: Pid) -> io::Result<LibcPidfd<K>> {
        typed!(self, PidfdOpen, ("{pid:?}"), self.kernel.pidfd_open(pid).map(|fd| LibcPidfd::new(fd, self.kernel.clone())))
    }
    #[inline]
    #[track_caller]
    fn prctl_set_memory_merge(&self, on: bool) -> io::Result<()> {
        typed!(self, PrctlSetMemoryMerge, ("{on}"), self.kernel.prctl(Prctl::SetMemoryMerge(on)).map(drop))
    }
    #[inline]
    #[track_caller]
    fn prctl_get_memory_merge(&self) -> io::Result<bool> {
        typed!(self, PrctlGetMemoryMerge, (""), self.kernel.prctl(Prctl::GetMemoryMerge).map(|v| v != 0))
    }
    #[inline]
    #[track_caller]
    fn prctl_set_thp_disable(&self, on: bool) -> io::Result<()> {
        typed!(self, PrctlSetThpDisable, ("{on}"), self.kernel.prctl(Prctl::SetThpDisable(on)).map(drop))
    }
    #[inline]
    #[track_caller]
    fn prctl_get_thp_disable(&self) -> io::Result<bool> {
        typed!(self, PrctlGetThpDisable, (""), self.kernel.prctl(Prctl::GetThpDisable).map(|v| v != 0))
    }
    #[inline]
    #[track_caller]
    fn pthread_getattr_np(&self) -> io::Result<ThreadStack> {
        typed!(self, PthreadGetattrNp, (""), self.kernel.pthread_getattr_np())
    }
    #[inline]
    #[track_caller]
    fn pthread_self(&self) -> Pthread {
        typed!(@sure self, PthreadSelf, (""), self.kernel.pthread_self())
    }
    #[inline]
    #[track_caller]
    fn uname(&self) -> io::Result<Uname> {
        typed!(self, Uname, (""), self.kernel.uname())
    }
    #[inline]
    #[track_caller]
    fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit> {
        typed!(self, Getrlimit, ("{resource:?}"), self.kernel.getrlimit(resource))
    }
    #[inline]
    #[track_caller]
    fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()> {
        typed!(self, Setrlimit, ("{resource:?} {limit:?}"), self.kernel.setrlimit(resource, limit))
    }
    #[inline]
    #[track_caller]
    fn geteuid(&self) -> u32 {
        typed!(@sure self, Geteuid, (""), self.kernel.geteuid())
    }
    #[inline]
    #[track_caller]
    fn getuid(&self) -> u32 {
        typed!(@sure self, Getuid, (""), self.kernel.getuid())
    }
    #[inline]
    #[track_caller]
    fn capget(&self) -> io::Result<CapSet> {
        typed!(self, Capget, (""), self.kernel.capget())
    }
    #[inline]
    #[track_caller]
    fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()> {
        typed!(self, SchedSetaffinity, ("{pid:?} {set:?}"), self.kernel.sched_setaffinity(pid, set))
    }
    #[inline]
    #[track_caller]
    fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet> {
        typed!(self, SchedGetaffinity, ("{pid:?}"), self.kernel.sched_getaffinity(pid))
    }
    #[inline]
    #[track_caller]
    fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()> {
        typed!(self, SchedSetscheduler, ("{pid:?} {policy:?} {priority}"), self.kernel.sched_setscheduler(pid, policy, priority))
    }
    #[inline]
    #[track_caller]
    fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy> {
        typed!(self, SchedGetscheduler, ("{pid:?}"), self.kernel.sched_getscheduler(pid))
    }
    #[inline]
    #[track_caller]
    fn sched_getcpu(&self) -> io::Result<u32> {
        typed!(self, SchedGetcpu, (""), self.kernel.sched_getcpu())
    }
    /// Sets the nice value of `pid`, or of the calling thread (its `gettid`, through the kernel).
    #[inline]
    #[track_caller]
    fn setpriority(&self, pid: Option<Pid>, nice: i32) -> io::Result<()> {
        typed!(self, Setpriority, ("{pid:?} {nice}"), {
            let who = match pid {
                Some(p) => p,
                // `setpriority(PRIO_PROCESS)` takes a thread's ID for that thread alone.
                None => Pid::from_raw(self.kernel.gettid().as_raw()).expect("invariant: an ID is positive"),
            };
            self.kernel.setpriority(who, nice)
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, arg: *mut c_void, stack: &LibcMapping<K>, flags: CloneVm) -> io::Result<Pid> {
        // SAFETY: the caller's contract (`Os::clone_vm`'s `# Safety`), passed on.
        typed!(self, CloneVm, ("{stack:?} {flags:?}"), unsafe { self.clone_vm_body(body, arg, stack, flags) })
    }
    #[inline]
    #[track_caller]
    unsafe fn iommufd_option(&self, iommufd: &impl AsDescriptor<Self>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64> {
        typed!(self, IommufdOption, ("{} {option:?} {object_id} {set:?}", iommufd.as_descriptor()), 'call: {
            let fd = ok!('call, iommufd.as_descriptor().fd());
            // SAFETY: `iommufd` is a `/dev/iommu` descriptor (this fn's `# Safety`).
            unsafe { self.kernel.iommufd_option(fd, option, object_id, set) }
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn iommufd_iova_ranges(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32) -> io::Result<IovaRanges> {
        typed!(self, IommufdIovaRanges, ("{} {ioas_id}", iommufd.as_descriptor()), 'call: {
            let fd = ok!('call, iommufd.as_descriptor().fd());
            // SAFETY: `iommufd` is a `/dev/iommu` descriptor (this fn's `# Safety`).
            unsafe { self.kernel.iommufd_iova_ranges(fd, ioas_id) }
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn iommufd_map(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, map: &LibcMapping<K>, range: Range<usize>, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
        typed!(self, IommufdMap, ("{} {ioas_id} {map:?} {range:?} {iova:#x} {flags:?}", iommufd.as_descriptor()), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            let fd = ok!('call, iommufd.as_descriptor().fd());
            // SAFETY: `iommufd` is a `/dev/iommu` descriptor, and the device's access to the range
            // is the caller's to keep apart from Rust references (this fn's `# Safety`); the
            // range is inside `map`'s run (checked by `run_of`), memory the caller owns.
            unsafe { self.kernel.iommufd_map(fd, ioas_id, p.addr().get(), n as u64, iova, flags) }
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn iommufd_unmap(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64> {
        typed!(self, IommufdUnmap, ("{} {ioas_id} {iova:#x} {length:#x}", iommufd.as_descriptor()), 'call: {
            let fd = ok!('call, iommufd.as_descriptor().fd());
            // SAFETY: `iommufd` is a `/dev/iommu` descriptor (this fn's `# Safety`).
            unsafe { self.kernel.iommufd_unmap(fd, ioas_id, iova, length) }
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn dfl_port_dma_map(&self, port: &impl AsDescriptor<Self>, map: &LibcMapping<K>, range: Range<usize>) -> io::Result<u64> {
        typed!(self, DflPortDmaMap, ("{} {map:?} {range:?}", port.as_descriptor()), 'call: {
            let (p, n) = ok!('call, run_of(map, &range));
            let fd = ok!('call, port.as_descriptor().fd());
            // SAFETY: `port` is a DFL port descriptor, and the accelerator's access to the range
            // is the caller's to keep apart from Rust references (this fn's `# Safety`); the
            // range is inside `map`'s run (checked by `run_of`).
            unsafe { self.kernel.dfl_port_dma_map(fd, p.addr().get(), n as u64) }
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn dfl_port_dma_unmap(&self, port: &impl AsDescriptor<Self>, iova: u64) -> io::Result<()> {
        typed!(self, DflPortDmaUnmap, ("{} {iova:#x}", port.as_descriptor()), 'call: {
            let fd = ok!('call, port.as_descriptor().fd());
            // SAFETY: `port` is a DFL port descriptor (this fn's `# Safety`).
            unsafe { self.kernel.dfl_port_dma_unmap(fd, iova) }
        })
    }
}
