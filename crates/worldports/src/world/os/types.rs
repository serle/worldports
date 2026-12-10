//! The values `Os`'s calls take and answer: each the kernel's integer in a `#[repr(transparent)]`
//! newtype with named constants (the contract names no dependency's type), or a small
//! record of the kernel's answer.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{
    fmt,
    num::NonZeroI32,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use std::{io, string::String, vec::Vec};

use crate::world::flags::flag_set;

flag_set! {
    /// A mapping's protection (`mmap(2)`'s `prot`).
    #[derive(Default)]
    Prot(i32) {
        /// No access (`PROT_NONE`, zero): a reservation or a guard.
        NONE = 0;
        /// Readable (`PROT_READ`).
        READ = 1;
        /// Writable (`PROT_WRITE`).
        WRITE = 2;
        /// Readable and writable.
        READ_WRITE = 1 | 2;
        /// Executable (`PROT_EXEC`).
        EXEC = 4;
    }
}

flag_set! {
    /// How a mapping is made (`mmap(2)`'s `flags`): exactly one of `SHARED` and `PRIVATE`, plus
    /// any of the rest. `MAP_FIXED` is not here: it is `Os::mmap_fixed`'s alone.
    MapFlags(i32) {
        /// Shared with every other mapping of the object (`MAP_SHARED`).
        SHARED = 1;
        /// Copies-on-write, private to this mapping (`MAP_PRIVATE`).
        PRIVATE = 2;
        /// Huge pages of the default size (`MAP_HUGETLB`); `huge_shift(n)` names the size.
        HUGETLB = 0x40000;
        /// Reserves no swap or huge pages (`MAP_NORESERVE`).
        NORESERVE = 0x4000;
        /// A stack (`MAP_STACK`).
        STACK = 0x20000;
        /// Fault every page in now (`MAP_POPULATE`).
        POPULATE = 0x8000;
    }
}

impl MapFlags {
    /// Returns these flags with `MAP_HUGETLB` and the page size `1 << shift` (`n <<
    /// MAP_HUGE_SHIFT`): `huge_shift(21)` is 2 MiB pages, `huge_shift(30)` 1 GiB.
    #[must_use]
    pub const fn huge_shift(self, shift: u32) -> Self {
        Self(self.0 | 0x40000 | ((shift.cast_signed() & 0x3f) << 0x1a))
    }
    /// Returns the huge page size these flags ask for, if `HUGETLB` is set: the size `huge_shift`
    /// named, or `default` (the machine's default huge page) when it named none.
    #[must_use]
    pub const fn huge_page(self, default: usize) -> Option<usize> {
        if self.0 & 0x40000 == 0 {
            return None;
        }
        let shift = (self.0 >> 0x1a) & 0x3f;
        if shift == 0 { Some(default) } else { Some(1usize << shift.cast_unsigned()) }
    }
}

flag_set! {
    /// What `Os::msync` does (`msync(2)`'s flags).
    MsyncFlags(i32) {
        /// Writes back and waits (`MS_SYNC`): a durability point.
        SYNC = 4;
        /// Schedule the write-back (`MS_ASYNC`).
        ASYNC = 1;
        /// Invalidate other mappings (`MS_INVALIDATE`).
        INVALIDATE = 2;
    }
}

flag_set! {
    /// What `Os::mlockall` locks (`mlockall(2)`'s flags).
    MlockAllFlags(i32) {
        /// Every page mapped now (`MCL_CURRENT`).
        CURRENT = 1;
        /// Every page mapped from now on (`MCL_FUTURE`).
        FUTURE = 2;
        /// Locks pages as they are faulted in (`MCL_ONFAULT`).
        ONFAULT = 4;
    }
}

/// A NUMA memory policy (`set_mempolicy(2)`'s `mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MemPolicy {
    /// `MPOL_DEFAULT`.
    Default,
    /// `MPOL_PREFERRED`.
    Preferred,
    /// `MPOL_BIND`.
    Bind,
    /// `MPOL_INTERLEAVE`.
    Interleave,
    /// `MPOL_LOCAL`.
    Local,
    /// `MPOL_PREFERRED_MANY`.
    PreferredMany,
    /// `MPOL_WEIGHTED_INTERLEAVE`.
    WeightedInterleave,
}

impl MemPolicy {
    /// Returns the kernel's value.
    #[must_use]
    pub const fn bits(self) -> i32 {
        match self {
            Self::Default => 0,
            Self::Preferred => 1,
            Self::Bind => 2,
            Self::Interleave => 3,
            Self::Local => 4,
            Self::PreferredMany => 5,
            Self::WeightedInterleave => 6,
        }
    }
    /// Returns the policy of the kernel's value, if it is one.
    #[must_use]
    pub const fn from_bits(v: i32) -> Option<Self> {
        Some(match v {
            0 => Self::Default,
            1 => Self::Preferred,
            2 => Self::Bind,
            3 => Self::Interleave,
            4 => Self::Local,
            5 => Self::PreferredMany,
            6 => Self::WeightedInterleave,
            _ => return None,
        })
    }
}

flag_set! {
    /// How a thread's memory policy reads its nodes.
    ///
    /// `set_mempolicy(2)`'s mode flags, which `get_mempolicy(2)` answers with the mode.
    #[derive(Default)]
    MemPolicyFlags(i32) {
        /// The nodes are physical node IDs, never remapped when the cpuset changes
        /// (`MPOL_F_STATIC_NODES`).
        STATIC_NODES = 1 << 15;
        /// The nodes are relative to the cpuset's allowed nodes (`MPOL_F_RELATIVE_NODES`).
        RELATIVE_NODES = 1 << 14;
        /// NUMA balancing may move the pages within the nodes (`MPOL_F_NUMA_BALANCING`), with
        /// `MemPolicy::Bind` or `MemPolicy::PreferredMany` only.
        NUMA_BALANCING = 1 << 13;
    }
}

/// A thread's memory policy as `get_mempolicy(2)` answers it: the mode, its flags and its nodes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadMemPolicy {
    /// The mode.
    pub policy: MemPolicy,
    /// The mode's flags.
    pub flags: MemPolicyFlags,
    /// The nodes, empty for `MemPolicy::Default` and `MemPolicy::Local`.
    pub nodes: NodeMask,
}

/// The policy a thread starts with: `MemPolicy::Default`, no flags, no nodes.
impl Default for ThreadMemPolicy {
    fn default() -> Self {
        Self {
            policy: MemPolicy::Default,
            flags: MemPolicyFlags::empty(),
            nodes: NodeMask::default(),
        }
    }
}

flag_set! {
    /// How `Os::mbind` applies its policy (`mbind(2)`'s `flags`).
    #[derive(Default)]
    MbindFlags(u32) {
        /// Fails when a page is not on the policy's nodes (`MPOL_MF_STRICT`).
        STRICT = 1;
        /// Moves the pages this process alone maps (`MPOL_MF_MOVE`).
        MOVE = 2;
        /// Moves every page (`MPOL_MF_MOVE_ALL`, `CAP_SYS_NICE`).
        MOVE_ALL = 4;
    }
}

flag_set! {
    /// How `Os::move_pages` moves (`move_pages(2)`'s `flags`).
    #[derive(Default)]
    MoveFlags(i32) {
        /// Moves the pages this process alone maps (`MPOL_MF_MOVE`).
        MOVE = 2;
        /// Moves every page (`MPOL_MF_MOVE_ALL`).
        MOVE_ALL = 4;
    }
}

/// A set of NUMA nodes, as `mbind(2)` and `set_mempolicy(2)` take it: one bit per node.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct NodeMask(Vec<u64>);

impl NodeMask {
    /// Returns the mask of `nodes`.
    #[must_use]
    pub fn of(nodes: impl IntoIterator<Item = u32>) -> Self {
        let mut m = Self::default();
        for n in nodes {
            m.insert(n);
        }
        m
    }
    /// Adds node `n`.
    pub fn insert(&mut self, n: u32) {
        let (w, b) = ((n / 64) as usize, n % 64);
        if self.0.len() <= w {
            self.0.resize(w + 1, 0);
        }
        self.0[w] |= 1 << b;
    }
    /// Checks whether node `n` is in the mask.
    #[must_use]
    pub fn contains(&self, n: u32) -> bool {
        self.0.get((n / 64) as usize).is_some_and(|w| w & (1 << (n % 64)) != 0)
    }
    /// Returns the nodes in the mask, ascending.
    #[must_use]
    pub fn nodes(&self) -> Vec<u32> {
        (0..u32::try_from(self.0.len() * 64).unwrap_or(u32::MAX)).filter(|n| self.contains(*n)).collect()
    }
    /// Checks whether the mask is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }
    /// Returns the mask's words, as the kernel reads them.
    #[must_use]
    pub fn words(&self) -> &[u64] {
        &self.0
    }
    /// Returns the mask of the kernel's words.
    #[must_use]
    pub fn from_words(words: Vec<u64>) -> Self {
        Self(words)
    }
}

impl fmt::Debug for NodeMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.nodes()).finish()
    }
}

/// A set of CPUs, as `sched_setaffinity(2)` takes it.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct CpuSet(Vec<u64>);

impl CpuSet {
    /// Returns the set of `cpus`.
    #[must_use]
    pub fn of(cpus: impl IntoIterator<Item = u32>) -> Self {
        let mut s = Self::default();
        for c in cpus {
            s.insert(c);
        }
        s
    }
    /// Adds CPU `c`.
    pub fn insert(&mut self, c: u32) {
        let (w, b) = ((c / 64) as usize, c % 64);
        if self.0.len() <= w {
            self.0.resize(w + 1, 0);
        }
        self.0[w] |= 1 << b;
    }
    /// Checks whether CPU `c` is in the set.
    #[must_use]
    pub fn contains(&self, c: u32) -> bool {
        self.0.get((c / 64) as usize).is_some_and(|w| w & (1 << (c % 64)) != 0)
    }
    /// Returns the CPUs in the set, ascending.
    #[must_use]
    pub fn cpus(&self) -> Vec<u32> {
        (0..u32::try_from(self.0.len() * 64).unwrap_or(u32::MAX)).filter(|c| self.contains(*c)).collect()
    }
    /// Checks whether the set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }
}

impl fmt::Debug for CpuSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.cpus()).finish()
    }
}

/// A scheduling policy (`sched_setscheduler(2)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SchedPolicy {
    /// `SCHED_OTHER`.
    Other,
    /// `SCHED_FIFO`: real-time, first in first out.
    Fifo,
    /// `SCHED_RR`: real-time, round robin.
    RoundRobin,
    /// `SCHED_BATCH`.
    Batch,
    /// `SCHED_IDLE`.
    Idle,
}

impl SchedPolicy {
    /// Returns the kernel's value.
    #[must_use]
    pub const fn bits(self) -> i32 {
        match self {
            Self::Other => 0,
            Self::Fifo => 1,
            Self::RoundRobin => 2,
            Self::Batch => 3,
            Self::Idle => 5,
        }
    }
    /// Returns the policy of the kernel's value (`SCHED_RESET_ON_FORK` ignored), if it is one.
    #[must_use]
    pub const fn from_bits(v: i32) -> Option<Self> {
        Some(match v & !0x40000000 {
            0 => Self::Other,
            1 => Self::Fifo,
            2 => Self::RoundRobin,
            3 => Self::Batch,
            5 => Self::Idle,
            _ => return None,
        })
    }
    /// Checks whether it is a real-time policy (`FIFO`, `RR`).
    #[must_use]
    pub const fn real_time(self) -> bool {
        matches!(self, Self::Fifo | Self::RoundRobin)
    }
}

/// A resource limit (`getrlimit(2)`'s `resource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RlimitResource {
    /// `RLIMIT_MEMLOCK`: bytes locked in memory.
    Memlock,
    /// `RLIMIT_RTPRIO`: the highest real-time priority.
    Rtprio,
    /// `RLIMIT_NICE`: the lowest nice value, as `20 - limit`.
    Nice,
    /// `RLIMIT_STACK`: the main thread's stack.
    Stack,
    /// `RLIMIT_NOFILE`: open descriptors.
    Nofile,
    /// `RLIMIT_AS`: address space.
    As,
    /// `RLIMIT_CORE`: core file size.
    Core,
}

impl RlimitResource {
    /// Returns the kernel's value.
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            Self::Memlock => 8,
            Self::Rtprio => 14,
            Self::Nice => 13,
            Self::Stack => 3,
            Self::Nofile => 7,
            Self::As => 9,
            Self::Core => 4,
        }
    }
}

/// A resource's soft and hard limits; `None` is unlimited (`RLIM_INFINITY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rlimit {
    /// The limit the kernel enforces.
    pub soft: Option<u64>,
    /// The ceiling the soft limit may be raised to without privilege.
    pub hard: Option<u64>,
}

flag_set! {
    /// File seals (`fcntl(2)`'s `F_ADD_SEALS`).
    #[derive(Default)]
    Seals(i32) {
        /// No more seals (`F_SEAL_SEAL`).
        SEAL = 1;
        /// The size may not shrink (`F_SEAL_SHRINK`).
        SHRINK = 2;
        /// The size may not grow (`F_SEAL_GROW`).
        GROW = 4;
        /// The contents may not change (`F_SEAL_WRITE`).
        WRITE = 8;
        /// No new writable shared mapping (`F_SEAL_FUTURE_WRITE`).
        FUTURE_WRITE = 0x10;
        /// The mode's exec bits may not change (`F_SEAL_EXEC`).
        EXEC = 0x20;
    }
}

flag_set! {
    /// How `Os::memfd_create` makes the file (`memfd_create(2)`'s flags).
    #[derive(Default)]
    MemfdFlags(u32) {
        /// Closes on exec (`MFD_CLOEXEC`).
        CLOEXEC = 1;
        /// Seals may be added (`MFD_ALLOW_SEALING`).
        ALLOW_SEALING = 2;
        /// Not executable, sealed so (`MFD_NOEXEC_SEAL`).
        NOEXEC_SEAL = 0x0008;
        /// Huge pages (`MFD_HUGETLB`); `huge_shift(n)` names the size.
        HUGETLB = 4;
    }
}

impl MemfdFlags {
    /// Returns these flags with `MFD_HUGETLB` and the page size `1 << shift` (`n <<
    /// MFD_HUGE_SHIFT`).
    #[must_use]
    pub const fn huge_shift(self, shift: u32) -> Self {
        Self(self.0 | 4 | ((shift & 0x3f) << 26))
    }
    /// Returns the huge page size asked for, if `HUGETLB` is set (`default` when no size is named).
    #[must_use]
    pub const fn huge_page(self, default: usize) -> Option<usize> {
        if self.0 & 4 == 0 {
            return None;
        }
        let shift = (self.0 >> 26) & 0x3f;
        if shift == 0 { Some(default) } else { Some(1usize << shift) }
    }
}

/// A signal (`signal(7)`'s numbers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Signal(i32);

impl Signal {
    /// `SIGKILL`.
    pub const KILL: Self = Self(9);
    /// `SIGTERM`.
    pub const TERM: Self = Self(15);
    /// `SIGSTOP`: a stop signal, refused when aimed at a participant.
    pub const STOP: Self = Self(0x13);
    /// `SIGCONT`.
    pub const CONT: Self = Self(0x12);
    /// `SIGBUS`.
    pub const BUS: Self = Self(7);
    /// `SIGSEGV`.
    pub const SEGV: Self = Self(11);
    /// `SIGUSR1`.
    pub const USR1: Self = Self(10);
    /// `SIGUSR2`.
    pub const USR2: Self = Self(12);
    /// `SIGCHLD`.
    pub const CHLD: Self = Self(0x11);
    /// Signals 0: no signal, only the checks (`kill(pid, 0)`).
    pub const NONE: Self = Self(0);
    /// Returns the signal numbered `n`.
    #[must_use]
    pub const fn from_raw(n: i32) -> Self {
        Self(n)
    }
    /// Returns its number.
    #[must_use]
    pub const fn raw(self) -> i32 {
        self.0
    }
    /// Checks whether it stops a process (`SIGSTOP`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`).
    #[must_use]
    pub const fn stops(self) -> bool {
        matches!(self.0, 0x13..=0x16)
    }
}

/// One process's PID in the caller's namespace: never 0 or negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Pid(NonZeroI32);

impl Pid {
    /// PID 1, `init`: the parent an orphan is given.
    pub const INIT: Self = Self(NonZeroI32::new(1).expect("invariant: 1 is non-zero"));
    /// Returns the PID `n`, if it names one process (positive).
    #[must_use]
    pub const fn from_raw(n: i32) -> Option<Self> {
        if n <= 0 {
            return None;
        }
        match NonZeroI32::new(n) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }
    /// Returns its number.
    #[must_use]
    pub const fn raw(self) -> i32 {
        self.0.get()
    }
}

/// A capability (`capabilities(7)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cap {
    /// `CAP_IPC_LOCK`: lock memory past `RLIMIT_MEMLOCK`.
    IpcLock,
    /// `CAP_SYS_NICE`: real-time scheduling, lower nice values, `MPOL_MF_MOVE_ALL`.
    SysNice,
    /// `CAP_SYS_RESOURCE`: raise a hard limit.
    SysResource,
    /// `CAP_SYS_ADMIN`.
    SysAdmin,
    /// `CAP_NET_ADMIN`: network configuration.
    NetAdmin,
    /// `CAP_SYS_PTRACE`.
    SysPtrace,
}

impl Cap {
    /// Returns the capability's bit number.
    #[must_use]
    pub const fn bit(self) -> u32 {
        match self {
            Self::IpcLock => 14,
            Self::SysNice => 23,
            Self::SysResource => 24,
            Self::SysAdmin => 21,
            Self::NetAdmin => 12,
            Self::SysPtrace => 19,
        }
    }
}

/// A set of capabilities: the kernel's 64-bit mask (`CapEff` in `/proc/self/status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct CapSet(u64);

impl CapSet {
    /// Returns the set the kernel's mask `bits` holds (bit `n` is capability number `n`).
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }
    /// Returns the kernel's mask: bit `n` is capability number `n`.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }
    /// Returns whether `cap` is in the set.
    #[must_use]
    pub const fn has(self, cap: Cap) -> bool {
        self.0 & (1 << cap.bit()) != 0
    }
}

/// The kernel's identity (`uname(2)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uname {
    /// `sysname`: `Linux`.
    pub sysname: String,
    /// `nodename`: the host name.
    pub nodename: String,
    /// `release`: `7.0.0-44-generic`.
    pub release: String,
    /// `version`: the build string.
    pub version: String,
    /// `machine`: `x86_64`.
    pub machine: String,
}

/// The result of a `munmap` that kept part of the run: the runs still mapped before and after
/// the hole, each its own mapping.
#[derive(Debug)]
pub struct Unmapped<M> {
    /// The run before the unmapped range, when the range did not start at the run's start.
    pub head: Option<M>,
    /// The run after it, when the range did not reach the run's end.
    pub tail: Option<M>,
}

flag_set! {
    /// How `Os::getrandom` draws (`getrandom(2)`'s flags).
    #[derive(Default)]
    GetrandomFlags(u32) {
        /// Fails rather than wait for entropy (`GRND_NONBLOCK`).
        NONBLOCK = 1;
        /// Draws from the blocking pool (`GRND_RANDOM`).
        RANDOM = 2;
    }
}

/// A word `spin_until` watches: a 32-bit or a 64-bit atomic.
#[derive(Clone, Copy, Debug)]
pub enum Watched<'a> {
    /// A 32-bit word.
    U32(&'a AtomicU32),
    /// A 64-bit word.
    U64(&'a AtomicU64),
}

impl<'a> From<&'a AtomicU32> for Watched<'a> {
    fn from(w: &'a AtomicU32) -> Self {
        Self::U32(w)
    }
}
impl<'a> From<&'a AtomicU64> for Watched<'a> {
    fn from(w: &'a AtomicU64) -> Self {
        Self::U64(w)
    }
}

impl Watched<'_> {
    /// Loads the word's value now (`Acquire`), widened.
    #[must_use]
    pub fn load(self) -> u64 {
        match self {
            Self::U32(w) => u64::from(w.load(Ordering::Acquire)),
            Self::U64(w) => w.load(Ordering::Acquire),
        }
    }
}

/// The kernel's `struct ethtool_drvinfo`, the answer of `Os::ethtool_drvinfo`.
///
/// Named after the kernel's struct, an exception to the rule that names are spelled out: `Os`
/// names its calls and their answers as the kernel does, so this is found by the name the
/// kernel's documentation uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrvInfo {
    /// The driver's name (`mlx5_core`).
    pub driver: String,
    /// The driver's version.
    pub version: String,
    /// The firmware's version (`26.43.2026 (MT_0000000531)`).
    pub fw_version: String,
    /// The bus address (`0000:01:00.0`).
    pub bus_info: String,
}

/// The bounds of the calling thread's stack (`pthread_getattr_np(3)` and
/// `pthread_attr_getstack(3)`): its lowest address and its size, guard excluded.
///
/// Only `Os::pthread_getattr_np` makes one, so the stack calls that take it (`mlock_stack`,
/// `munlock_stack`, `mincore_stack`) reach a range the kernel mapped as a thread's stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadStack {
    /// The lowest address of the stack.
    pub addr: usize,
    /// Its size in bytes.
    pub len: usize,
}

/// A thread's handle, as `pthread_self(3)` answers it: the value `pthread_*` calls take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Pthread(u64);

impl Pthread {
    /// Returns the handle the C library's `pthread_t` `raw` is.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
    /// Returns the handle as the C library's `pthread_t`.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// How a wait ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WaitResult {
    /// A wake arrived (or, as the kernel allows, the wait ended spuriously).
    Woken,
    /// The word no longer held the expected value when the wait began.
    Changed,
    /// The deadline passed.
    TimedOut,
    /// A signal interrupted the wait.
    Interrupted,
}

/// A call's result when it gives back what it was handed on a refusal: the error, and the
/// mappings still the caller's.
pub type GivenBack<T, M> = Result<T, (io::Error, M)>;
