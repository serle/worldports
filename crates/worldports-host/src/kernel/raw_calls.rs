//! `RAW_CALLS`: the `Kernel` methods each typed call and each release of a resource may call.

use worldports::Call;

use super::RawCall;

/// The [`Kernel`](crate::Kernel) methods one typed call, or one release of a resource, may call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawCalls {
    /// The typed call's catalogue entry (`os.mmap_file`), or the release (`LibcMapping::drop`).
    pub entry: &'static str,
    /// The methods it may call, sorted by name. The hooks (`enter`, `leave`, `leak`,
    /// `hand_over`) are not listed: they make no real call.
    pub calls: &'static [RawCall],
}

impl RawCalls {
    const fn new(entry: &'static str, calls: &'static [RawCall]) -> Self {
        Self { entry, calls }
    }

    /// Returns the row of the typed call `C`, if it reaches a kernel at all.
    #[must_use]
    pub fn of<C: Call>() -> Option<&'static Self> {
        RAW_CALLS.iter().find(|r| r.entry == C::ENTRY)
    }

    /// Returns the row of the release `entry` (`LibcFd::drop`).
    #[must_use]
    pub fn of_release(entry: &str) -> Option<&'static Self> {
        RAW_CALLS.iter().find(|r| r.entry == entry && !r.entry.contains('.'))
    }
}

/// Every typed call of `Host`'s parts that reaches its [`Kernel`](crate::Kernel), and every
/// release, with the methods each may call, on any path (an error path's `close` included).
///
/// The files part's storage calls reach it; its whole-file and path calls are `std::fs`'s, as is
/// the spawn's search of `PATH`.
///
/// A simulator that models a typed call must override every method of its row, or that method
/// reaches the real kernel, unless its [`admits_real`](crate::Kernel::admits_real) refuses it:
/// `RAW_CALLS` lets its tests check it overrides each. A release has no `enter`: a resource's drop
/// calls `munmap` or `close` directly. The pure waits (`os.poll`, `os.poll_by`, `net.poll`,
/// `net.poll_by`, `futex_wait_by`, the spins, and the threads' locks, park and barrier), the
/// network's `_by` forms (each makes its plain call's typed call between waits), `net.stats`, the
/// fork guard and `processes.pid` are not here: they reach no `Kernel` method under their own
/// entry, and each wait asks `admits_real` before it waits.
/// `threads.spawn` makes no kernel call itself: the thread it starts opens its own pidfd
/// (`gettid`, `pidfd_open_thread`, and `close` when its handle is already gone), outside any
/// typed call, and its row is `LibcThreads::spawn thread`, listed with the releases.
///
/// ```
/// use worldports::os_calls::{MmapFile, Poll};
/// use worldports_host::{RawCall, RawCalls};
///
/// let row = RawCalls::of::<MmapFile>().expect("a kernel call");
/// assert_eq!(row.calls, [RawCall::Fstatfs, RawCall::Mmap]); // the hugetlbfs check, and the map
/// assert!(RawCalls::of::<Poll>().is_none()); // a wait: not a kernel call
/// ```
pub const RAW_CALLS: &[RawCalls] = &[
    RawCalls::new("fs.encryption_key_status", &[RawCall::IoctlGetEncryptionKeyStatus]),
    RawCalls::new("fs.encryption_policy", &[RawCall::IoctlGetEncryptionPolicy]),
    RawCalls::new("fs.fallocate", &[RawCall::Fallocate]),
    RawCalls::new("fs.file_flags", &[RawCall::IoctlGetflags]),
    RawCalls::new("fs.fstat", &[RawCall::Fstat]),
    RawCalls::new("fs.fstatfs", &[RawCall::Fstatfs]),
    RawCalls::new("fs.read_at", &[RawCall::Pread]),
    RawCalls::new("fs.read_at_with", &[RawCall::Preadv2]),
    RawCalls::new("fs.rename_at", &[RawCall::Renameat2]),
    RawCalls::new("fs.set_len", &[RawCall::Ftruncate]),
    RawCalls::new("fs.set_times", &[RawCall::Utimensat]),
    RawCalls::new("fs.statx", &[RawCall::Statx]),
    RawCalls::new("fs.sync_all", &[RawCall::Fsync]),
    RawCalls::new("fs.sync_data", &[RawCall::Fdatasync]),
    RawCalls::new("fs.sync_file_range", &[RawCall::SyncFileRange]),
    RawCalls::new("fs.write_at", &[RawCall::Pwrite]),
    RawCalls::new("fs.write_at_with", &[RawCall::Pwritev2]),
    RawCalls::new("net.dcb_get", &[RawCall::DcbGet]),
    RawCalls::new("net.ethtool_channels", &[RawCall::EthtoolChannels]),
    RawCalls::new("net.ethtool_drvinfo", &[RawCall::EthtoolDrvinfo]),
    RawCalls::new("net.ethtool_ringparam", &[RawCall::EthtoolRingparam]),
    RawCalls::new("net.ethtool_ts_info", &[RawCall::EthtoolTsInfo]),
    RawCalls::new("net.if_nametoindex", &[RawCall::IfNametoindex]),
    RawCalls::new("net.interfaces", &[RawCall::Getifaddrs]),
    RawCalls::new("net.local_addr", &[RawCall::Getsockname]),
    RawCalls::new("net.peer_addr", &[RawCall::Getpeername]),
    RawCalls::new("net.phc_gettime", &[RawCall::PhcGettime]),
    RawCalls::new("net.phc_offset", &[RawCall::PhcOffset]),
    RawCalls::new("net.phc_open", &[RawCall::EthtoolTsInfo, RawCall::PhcOpen]),
    RawCalls::new("net.rdma_dev_get", &[RawCall::RdmaDevGet]),
    RawCalls::new("net.rdma_sys_get", &[RawCall::RdmaSysGet]),
    RawCalls::new("net.received_socket", &[RawCall::Getsockopt]),
    RawCalls::new("net.recv", &[RawCall::Recvfrom]),
    RawCalls::new("net.recv_batch", &[RawCall::Recvmmsg]),
    RawCalls::new("net.recv_errqueue", &[RawCall::RecvErrqueue]),
    RawCalls::new("net.recv_fds", &[RawCall::RecvFds]),
    RawCalls::new("net.recv_from", &[RawCall::Recvfrom]),
    RawCalls::new("net.recv_msg", &[RawCall::Recvmsg]),
    RawCalls::new("net.resolve_by", &[RawCall::GaiCancel, RawCall::GaiSuspend, RawCall::GetaddrinfoA]),
    RawCalls::new("net.rtnl_getlink", &[RawCall::RtnlGetlink]),
    RawCalls::new("net.send", &[RawCall::Sendto]),
    RawCalls::new("net.send_batch", &[RawCall::Sendmmsg]),
    RawCalls::new("net.send_fds", &[RawCall::SendFds]),
    RawCalls::new("net.send_msg", &[RawCall::Sendmsg]),
    RawCalls::new("net.send_to", &[RawCall::Sendto]),
    RawCalls::new("net.setsockopt", &[RawCall::Setsockopt]),
    RawCalls::new("net.shutdown", &[RawCall::Shutdown]),
    RawCalls::new("net.sock_info", &[RawCall::Getsockopt]),
    RawCalls::new("net.socket_of", &[RawCall::Getsockopt]),
    RawCalls::new("net.take_error", &[RawCall::Getsockopt]),
    RawCalls::new("net.tcp_accept", &[RawCall::Accept4]),
    RawCalls::new("net.tcp_connect_start", &[RawCall::Close, RawCall::Connect, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.tcp_listen", &[RawCall::Bind, RawCall::Close, RawCall::Listen, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.tcp_socket", &[RawCall::Close, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.udp_bind", &[RawCall::Bind, RawCall::Close, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.udp_connect", &[RawCall::Connect]),
    RawCalls::new("net.unix_seqpacket_accept", &[RawCall::Accept4]),
    RawCalls::new("net.unix_seqpacket_connect", &[RawCall::Close, RawCall::Connect, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.unix_seqpacket_listen", &[RawCall::Bind, RawCall::Close, RawCall::Listen, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.unix_seqpacket_pair", &[RawCall::Socketpair]),
    RawCalls::new("net.unix_stream_accept", &[RawCall::Accept4]),
    RawCalls::new("net.unix_stream_connect", &[RawCall::Close, RawCall::Connect, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.unix_stream_listen", &[RawCall::Bind, RawCall::Close, RawCall::Listen, RawCall::Setsockopt, RawCall::Socket]),
    RawCalls::new("net.unix_stream_pair", &[RawCall::Socketpair]),
    RawCalls::new("os.add_seals", &[RawCall::Fcntl]),
    RawCalls::new("os.capget", &[RawCall::Capget]),
    RawCalls::new("os.clock_gettime", &[RawCall::ClockGettime]),
    RawCalls::new("os.clone_vm", &[RawCall::CloneVm]),
    RawCalls::new("os.dfl_port_dma_map", &[RawCall::DflPortDmaMap]),
    RawCalls::new("os.dfl_port_dma_unmap", &[RawCall::DflPortDmaUnmap]),
    RawCalls::new("os.dup", &[RawCall::Dup]),
    RawCalls::new("os.dup_cloexec", &[RawCall::DupCloexec]),
    RawCalls::new("os.eventfd", &[RawCall::Eventfd2]),
    RawCalls::new("os.eventfd_read", &[RawCall::Preadv2]),
    RawCalls::new("os.eventfd_read_by", &[RawCall::Preadv2]),
    RawCalls::new("os.eventfd_write", &[RawCall::Close, RawCall::Openat, RawCall::Read, RawCall::Write]),
    RawCalls::new("os.eventfd_write_by", &[RawCall::Close, RawCall::Openat, RawCall::Read, RawCall::Write]),
    RawCalls::new("os.fcntl_getfd", &[RawCall::Fcntl]),
    RawCalls::new("os.fcntl_getfl", &[RawCall::Fcntl]),
    RawCalls::new("os.fcntl_setfl", &[RawCall::Close, RawCall::Fcntl, RawCall::Getsockopt, RawCall::Openat, RawCall::Read]),
    RawCalls::new("os.get_mempolicy", &[RawCall::GetMempolicy]),
    RawCalls::new("os.get_seals", &[RawCall::Fcntl]),
    RawCalls::new("os.geteuid", &[RawCall::Geteuid]),
    RawCalls::new("os.getpgid", &[RawCall::Getpgid]),
    RawCalls::new("os.getpgrp", &[RawCall::Getpgrp]),
    RawCalls::new("os.getpid", &[RawCall::Getpid]),
    RawCalls::new("os.getppid", &[RawCall::Getppid]),
    RawCalls::new("os.getrlimit", &[RawCall::Getrlimit]),
    RawCalls::new("os.gettid", &[RawCall::Gettid]),
    RawCalls::new("os.getuid", &[RawCall::Getuid]),
    RawCalls::new("os.iommufd_iova_ranges", &[RawCall::IommufdIovaRanges]),
    RawCalls::new("os.iommufd_map", &[RawCall::IommufdMap]),
    RawCalls::new("os.iommufd_option", &[RawCall::IommufdOption]),
    RawCalls::new("os.iommufd_unmap", &[RawCall::IommufdUnmap]),
    RawCalls::new("os.kcmp_file", &[RawCall::KcmpFile]),
    RawCalls::new("os.madvise", &[RawCall::Madvise]),
    RawCalls::new("os.madvise_collapse", &[RawCall::Madvise]),
    RawCalls::new("os.madvise_guard_install", &[RawCall::Madvise]),
    RawCalls::new("os.madvise_hugepage", &[RawCall::Madvise]),
    RawCalls::new("os.madvise_populate", &[RawCall::Madvise]),
    RawCalls::new("os.mbind", &[RawCall::Mbind]),
    RawCalls::new("os.memfd_create", &[RawCall::MemfdCreate]),
    RawCalls::new("os.memfd_secret", &[RawCall::MemfdSecret]),
    RawCalls::new("os.mincore", &[RawCall::Mincore]),
    RawCalls::new("os.mincore_stack", &[RawCall::Mincore]),
    RawCalls::new("os.mlock", &[RawCall::Mlock]),
    RawCalls::new("os.mlock2", &[RawCall::Mlock2]),
    RawCalls::new("os.mlock_stack", &[RawCall::Mlock]),
    RawCalls::new("os.mlockall", &[RawCall::Mlockall]),
    RawCalls::new("os.mmap_anon", &[RawCall::DefaultHugePage, RawCall::Mmap]),
    RawCalls::new("os.mmap_anon_at", &[RawCall::DefaultHugePage, RawCall::Mmap]),
    RawCalls::new("os.mmap_file", &[RawCall::Fstatfs, RawCall::Mmap]),
    RawCalls::new("os.mmap_fixed", &[RawCall::Mmap]),
    RawCalls::new("os.move_pages", &[RawCall::MovePages]),
    RawCalls::new("os.mprotect", &[RawCall::Mprotect]),
    RawCalls::new("os.mseal", &[RawCall::Mseal]),
    RawCalls::new("os.msync", &[RawCall::Msync]),
    RawCalls::new("os.munlock", &[RawCall::Munlock]),
    RawCalls::new("os.munlock_stack", &[RawCall::Munlock]),
    RawCalls::new("os.munlockall", &[RawCall::Munlockall]),
    RawCalls::new("os.munmap", &[RawCall::Munmap]),
    RawCalls::new("os.munmap_adjacent", &[RawCall::Munmap]),
    RawCalls::new("os.pagemap_scan", &[RawCall::PagemapScan]),
    RawCalls::new("os.pagemap_scan_addresses", &[RawCall::PagemapScan]),
    RawCalls::new("os.pidfd_open", &[RawCall::PidfdOpen]),
    RawCalls::new("os.poller_add", &[RawCall::EpollCtl]),
    RawCalls::new("os.poller_create", &[RawCall::EpollCreate1]),
    RawCalls::new("os.poller_delete", &[RawCall::EpollCtl]),
    RawCalls::new("os.poller_modify", &[RawCall::EpollCtl]),
    RawCalls::new("os.prctl_get_memory_merge", &[RawCall::Prctl]),
    RawCalls::new("os.prctl_get_thp_disable", &[RawCall::Prctl]),
    RawCalls::new("os.prctl_set_memory_merge", &[RawCall::Prctl]),
    RawCalls::new("os.prctl_set_name", &[RawCall::Prctl]),
    RawCalls::new("os.prctl_set_pdeathsig", &[RawCall::Prctl]),
    RawCalls::new("os.prctl_set_thp_disable", &[RawCall::Prctl]),
    RawCalls::new("os.process_exists", &[RawCall::Kill]),
    RawCalls::new("os.process_madvise", &[RawCall::ProcessMadvise]),
    RawCalls::new("os.process_madvise_discard", &[RawCall::ProcessMadvise]),
    RawCalls::new("os.nvme_identify", &[RawCall::NvmeIdentify, RawCall::NvmeNsId, RawCall::Statx]),
    RawCalls::new("os.nvme_namespace", &[RawCall::NvmeIdentify, RawCall::NvmeNsId, RawCall::Statx]),
    RawCalls::new("os.pthread_getattr_np", &[RawCall::PthreadGetattrNp]),
    RawCalls::new("os.pthread_self", &[RawCall::PthreadSelf]),
    RawCalls::new("os.ring_fill", &[]),
    RawCalls::new("os.ring_fill_at", &[]),
    RawCalls::new("os.ring_give_back", &[]),
    RawCalls::new("os.ring_new_recv_group", &[RawCall::IoUringRegisterMemory, RawCall::Mmap, RawCall::Munmap]),
    RawCalls::new("os.ring_recv_group", &[]),
    RawCalls::new("os.ring_next", &[RawCall::IoUringRegister]),
    RawCalls::new("os.ring_push", &[]),
    RawCalls::new("os.ring_push_chain", &[]),
    RawCalls::new("os.ring_register", &[RawCall::Getsockopt, RawCall::IoUringRegister, RawCall::NvmeNsId, RawCall::Statx]),
    RawCalls::new("os.ring_set_len", &[]),
    RawCalls::new(
        "os.ring_setup",
        &[
            RawCall::Close,
            RawCall::IoUringRegister,
            RawCall::IoUringRegisterMemory,
            RawCall::IoUringSetup,
            RawCall::Mmap,
            RawCall::Munmap,
        ],
    ),
    RawCalls::new("os.ring_slot_bytes_mut", &[]),
    RawCalls::new("os.ring_stats", &[]),
    RawCalls::new("os.ring_take_slot", &[]),
    RawCalls::new("os.ring_unregister", &[RawCall::IoUringRegister]),
    RawCalls::new("os.sched_getaffinity", &[RawCall::SchedGetaffinity]),
    RawCalls::new("os.sched_getcpu", &[RawCall::SchedGetcpu]),
    RawCalls::new("os.sched_getscheduler", &[RawCall::SchedGetscheduler]),
    RawCalls::new("os.sched_setaffinity", &[RawCall::SchedSetaffinity]),
    RawCalls::new("os.sched_setscheduler", &[RawCall::SchedSetscheduler]),
    RawCalls::new("os.set_mempolicy", &[RawCall::SetMempolicy]),
    RawCalls::new("os.setpgid", &[RawCall::Setpgid]),
    RawCalls::new("os.setpriority", &[RawCall::Gettid, RawCall::Setpriority]),
    RawCalls::new("os.setrlimit", &[RawCall::Setrlimit]),
    RawCalls::new("os.umask", &[RawCall::Close, RawCall::Openat, RawCall::Read]),
    RawCalls::new("os.uname", &[RawCall::Uname]),
    RawCalls::new("os.waitpid_wall", &[RawCall::Wait4]),
    RawCalls::new("os.waitpid_wall_by", &[RawCall::Close, RawCall::PidfdOpen, RawCall::Wait4]),
    RawCalls::new("processes.exit", &[RawCall::Exit]),
    RawCalls::new("processes.fork_worker_by", &[RawCall::Close, RawCall::Fcntl, RawCall::Getrlimit]),
    RawCalls::new("processes.read", &[RawCall::Close, RawCall::Openat, RawCall::Preadv2, RawCall::Read, RawCall::Recvfrom]),
    RawCalls::new("processes.read_by", &[RawCall::Close, RawCall::Openat, RawCall::Preadv2, RawCall::Read, RawCall::Recvfrom]),
    RawCalls::new(
        "processes.spawn",
        &[
            RawCall::Close,
            RawCall::Fcntl,
            RawCall::Getrlimit,
            RawCall::Openat,
            RawCall::PidfdGetpid,
            RawCall::PidfdSendSignal,
            RawCall::PidfdSpawn,
            RawCall::Pipe2,
            RawCall::Waitid,
        ],
    ),
    RawCalls::new("processes.stdin", &[RawCall::Close, RawCall::DupCloexec, RawCall::Fstatfs, RawCall::Openat, RawCall::Statx]),
    RawCalls::new("processes.wait", &[RawCall::PidfdGetInfo, RawCall::Waitid]),
    RawCalls::new("processes.wait_by", &[RawCall::PidfdGetInfo, RawCall::Waitid]),
    RawCalls::new("processes.write", &[RawCall::Pwritev2]),
    RawCalls::new("processes.write_by", &[RawCall::Pwritev2]),
    RawCalls::new("random.fill", &[RawCall::Getrandom]),
    RawCalls::new("shm.create", &[RawCall::Close, RawCall::Ftruncate, RawCall::MemfdCreate, RawCall::Mmap, RawCall::ShmOpen]),
    RawCalls::new("shm.open", &[RawCall::Close, RawCall::Fstat, RawCall::Mmap, RawCall::ShmOpen]),
    RawCalls::new("shm.unlink", &[RawCall::ShmUnlink]),
    RawCalls::new("signals.disposition", &[RawCall::Sigaction]),
    RawCalls::new("signals.ignore", &[RawCall::Sigaction]),
    RawCalls::new("signals.kill", &[RawCall::Kill]),
    RawCalls::new("signals.killpg", &[RawCall::Killpg]),
    RawCalls::new("signals.pidfd_send_signal", &[RawCall::PidfdSendSignal]),
    RawCalls::new("signals.pthread_sigmask", &[RawCall::PthreadSigmask]),
    RawCalls::new("signals.raise", &[RawCall::Getpid, RawCall::Gettid, RawCall::Tgkill]),
    RawCalls::new("signals.recv", &[RawCall::Preadv2]),
    RawCalls::new("signals.recv_by", &[RawCall::Preadv2]),
    RawCalls::new("signals.sigaction", &[RawCall::Sigaction]),
    RawCalls::new("signals.sigaltstack", &[RawCall::Sigaltstack]),
    RawCalls::new("signals.subscribe", &[RawCall::Eventfd2, RawCall::Preadv2, RawCall::Sigaction]),
    RawCalls::new("signals.tgkill", &[RawCall::Getpid, RawCall::Tgkill]),
    RawCalls::new("threads.join", &[RawCall::Close, RawCall::Openat]),
    RawCalls::new("threads.join_by", &[RawCall::Close]),
    RawCalls::new("threads.spawn", &[]),
    RawCalls::new("threads.yield_now", &[RawCall::SchedYield]),
    RawCalls::new("LibcMapping::drop", &[RawCall::Munmap]),
    RawCalls::new("LibcFd::drop", &[RawCall::Close]),
    RawCalls::new("PosixRegion::drop", &[RawCall::Close, RawCall::Munmap]),
    RawCalls::new("LibcJoinHandle::drop", &[RawCall::Close]),
    RawCalls::new("LibcRing::drop", &[RawCall::Close, RawCall::IoUringRegister, RawCall::Munmap]),
    RawCalls::new("LibcChild::drop", &[RawCall::Close, RawCall::PidfdGetInfo, RawCall::PidfdSendSignal, RawCall::Waitid]),
    RawCalls::new("LibcThreads::spawn thread", &[RawCall::Close, RawCall::Gettid, RawCall::PidfdOpenThread]),
];
