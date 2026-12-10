//! `RAW_CALLS`: the `Kernel` methods each typed call and each release of a resource may call.

/// The [`Kernel`](crate::Kernel) methods one typed call, or one release of a resource, may call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawCalls {
    /// The typed call's catalogue entry (`os.mmap_file`), or the release (`LibcMapping::drop`,
    /// `Leak::leak`, `IntoOwnedFd::into_owned_fd`).
    pub entry: &'static str,
    /// The methods it may call, by name, sorted. `enter` and `leave`
    /// are not listed: every typed call makes them, and no release does.
    pub calls: &'static [&'static str],
}

impl RawCalls {
    const fn new(entry: &'static str, calls: &'static [&'static str]) -> Self {
        Self { entry, calls }
    }

    /// Returns the row of `entry`, if it reaches a kernel at all.
    #[must_use]
    pub fn of(entry: &str) -> Option<&'static Self> {
        RAW_CALLS.iter().find(|r| r.entry == entry)
    }
}

/// Every typed call of `Host`'s parts that reaches its [`Kernel`](crate::Kernel), and every
/// release, with the methods each may call, on any path (an error path's `close` included).
///
/// A simulator that models a typed call must override every method of its row, or that method
/// reaches the real kernel: `RAW_CALLS` lets its tests check it does. A release has no
/// `enter`: a resource's drop calls `munmap` or `close` directly. The waits, the spins, the
/// fork guard and `fork_worker` are not here: they never reach a `Kernel`.
///
/// ```
/// use worldports_host::RawCalls;
///
/// let row = RawCalls::of("os.mmap_file").expect("a kernel call");
/// assert_eq!(row.calls, ["fstatfs", "mmap"]); // the hugetlbfs check, and the map
/// assert!(RawCalls::of("os.poll").is_none()); // a wait: not a kernel call
/// ```
pub const RAW_CALLS: &[RawCalls] = &[
    RawCalls::new("os.add_seals", &["fcntl"]),
    RawCalls::new("os.capget", &["capget"]),
    RawCalls::new("os.clone_vm", &["clone_vm"]),
    RawCalls::new("os.clock_gettime", &["clock_gettime"]),
    RawCalls::new("os.close", &["close"]),
    RawCalls::new("os.dfl_port_dma_map", &["dfl_port_dma_map"]),
    RawCalls::new("os.dfl_port_dma_unmap", &["dfl_port_dma_unmap"]),
    RawCalls::new("os.dup", &["dup"]),
    RawCalls::new("os.dup_cloexec", &["dup_cloexec"]),
    RawCalls::new("os.ethtool_drvinfo", &["ethtool_drvinfo"]),
    RawCalls::new("os.fcntl_getfd", &["fcntl"]),
    RawCalls::new("os.fcntl_getfl", &["fcntl"]),
    RawCalls::new("os.geteuid", &["geteuid"]),
    RawCalls::new("os.get_mempolicy", &["get_mempolicy"]),
    RawCalls::new("os.getpid", &["getpid"]),
    RawCalls::new("os.getppid", &["getppid"]),
    RawCalls::new("os.getrandom", &["getrandom"]),
    RawCalls::new("os.getrlimit", &["getrlimit"]),
    RawCalls::new("os.get_seals", &["fcntl"]),
    RawCalls::new("os.gettid", &["gettid"]),
    RawCalls::new("os.getuid", &["getuid"]),
    RawCalls::new("os.iommufd_iova_ranges", &["iommufd_iova_ranges"]),
    RawCalls::new("os.iommufd_map", &["iommufd_map"]),
    RawCalls::new("os.iommufd_option", &["iommufd_option"]),
    RawCalls::new("os.iommufd_unmap", &["iommufd_unmap"]),
    RawCalls::new("os.kcmp_file", &["kcmp_file"]),
    RawCalls::new("os.kill", &["kill"]),
    RawCalls::new("os.madvise", &["madvise"]),
    RawCalls::new("os.madvise_collapse", &["madvise"]),
    RawCalls::new("os.madvise_guard_install", &["madvise"]),
    RawCalls::new("os.madvise_hugepage", &["madvise"]),
    RawCalls::new("os.madvise_populate", &["madvise"]),
    RawCalls::new("os.mbind", &["mbind"]),
    RawCalls::new("os.memfd_create", &["memfd_create"]),
    RawCalls::new("os.memfd_secret", &["memfd_secret"]),
    RawCalls::new("os.mincore", &["mincore"]),
    RawCalls::new("os.mincore_stack", &["mincore"]),
    RawCalls::new("os.mlock", &["mlock"]),
    RawCalls::new("os.mlock2", &["mlock2"]),
    RawCalls::new("os.mlockall", &["mlockall"]),
    RawCalls::new("os.mlock_stack", &["mlock"]),
    RawCalls::new("os.mmap_anon", &["default_huge_page", "mmap"]),
    RawCalls::new("os.mmap_anon_at", &["default_huge_page", "mmap"]),
    RawCalls::new("os.mmap_file", &["fstatfs", "mmap"]),
    RawCalls::new("os.mmap_fixed", &["mmap"]),
    RawCalls::new("os.move_pages", &["move_pages"]),
    RawCalls::new("os.mprotect", &["mprotect"]),
    RawCalls::new("os.mseal", &["mseal"]),
    RawCalls::new("os.msync", &["msync"]),
    RawCalls::new("os.munlock", &["munlock"]),
    RawCalls::new("os.munlockall", &["munlockall"]),
    RawCalls::new("os.munlock_stack", &["munlock"]),
    RawCalls::new("os.munmap", &["munmap"]),
    RawCalls::new("os.munmap_adjacent", &["munmap"]),
    RawCalls::new("os.pagemap_scan", &["pagemap_scan"]),
    RawCalls::new("os.pagemap_scan_addresses", &["pagemap_scan"]),
    RawCalls::new("os.pidfd_open", &["pidfd_open"]),
    RawCalls::new("os.prctl_get_memory_merge", &["prctl"]),
    RawCalls::new("os.prctl_get_thp_disable", &["prctl"]),
    RawCalls::new("os.prctl_set_memory_merge", &["prctl"]),
    RawCalls::new("os.prctl_set_thp_disable", &["prctl"]),
    RawCalls::new("os.process_madvise", &["process_madvise"]),
    RawCalls::new("os.process_madvise_discard", &["process_madvise"]),
    RawCalls::new("os.pthread_getattr_np", &["pthread_getattr_np"]),
    RawCalls::new("os.pthread_self", &["pthread_self"]),
    RawCalls::new("os.recv_fds", &["recv_fds"]),
    RawCalls::new("os.sched_getaffinity", &["sched_getaffinity"]),
    RawCalls::new("os.sched_getcpu", &["sched_getcpu"]),
    RawCalls::new("os.sched_getscheduler", &["sched_getscheduler"]),
    RawCalls::new("os.sched_setaffinity", &["sched_setaffinity"]),
    RawCalls::new("os.sched_setscheduler", &["sched_setscheduler"]),
    RawCalls::new("os.send_fds", &["send_fds"]),
    RawCalls::new("os.set_mempolicy", &["set_mempolicy"]),
    RawCalls::new("os.setpriority", &["gettid", "setpriority"]),
    RawCalls::new("os.setrlimit", &["setrlimit"]),
    RawCalls::new("os.uname", &["uname"]),
    RawCalls::new("os.unix_accept", &["unix_accept"]),
    RawCalls::new("os.unix_bind", &["unix_bind"]),
    RawCalls::new("os.unix_connect", &["unix_connect"]),
    RawCalls::new("os.unix_pair", &["unix_pair"]),
    RawCalls::new("os.waitpid_wall", &["waitpid_wall"]),
    RawCalls::new("shm.create", &["close", "ftruncate", "memfd_create", "mmap", "shm_open"]),
    RawCalls::new("shm.open", &["close", "fstat", "mmap", "shm_open"]),
    RawCalls::new("shm.unlink", &["shm_unlink"]),
    RawCalls::new("LibcMapping::drop", &["munmap"]),
    RawCalls::new("LibcFd::drop", &["close"]),
    RawCalls::new("LibcSocket::drop", &["close"]),
    RawCalls::new("PosixRegion::drop", &["close", "munmap"]),
    RawCalls::new("Leak::leak", &["leak"]),
    RawCalls::new("IntoOwnedFd::into_owned_fd", &["hand_over"]),
];
