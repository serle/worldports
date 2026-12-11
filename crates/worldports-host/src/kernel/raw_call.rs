//! [`RawCall`]: one name for each [`Kernel`](crate::Kernel) method and each wait, so a kernel says
//! which real calls it admits by a name that cannot be misspelt.

use core::fmt;

/// Writes [`RawCall`] and its names from one list.
macro_rules! raw_call {
    ($($(#[$doc:meta])* $variant:ident = $name:literal,)*) => {
        /// A real call or wait a kernel may admit: one variant per [`Kernel`](crate::Kernel) method,
        /// and one per wait the typed parts make outside the trait.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum RawCall {
            $($(#[$doc])* $variant,)*
        }

        impl RawCall {
            /// Every raw call, in the list's order.
            pub const ALL: &[Self] = &[$(Self::$variant),*];

            /// Returns its name: the `Kernel` method's (`"mmap"`), or the wait's (`"ppoll"`).
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
        }
    };
}

raw_call! {
    #[doc = "`Kernel::mmap`."]
    Mmap = "mmap",
    #[doc = "`Kernel::munmap`."]
    Munmap = "munmap",
    #[doc = "`Kernel::mprotect`."]
    Mprotect = "mprotect",
    #[doc = "`Kernel::madvise`."]
    Madvise = "madvise",
    #[doc = "`Kernel::process_madvise`."]
    ProcessMadvise = "process_madvise",
    #[doc = "`Kernel::msync`."]
    Msync = "msync",
    #[doc = "`Kernel::mseal`."]
    Mseal = "mseal",
    #[doc = "`Kernel::mincore`."]
    Mincore = "mincore",
    #[doc = "`Kernel::mlock`."]
    Mlock = "mlock",
    #[doc = "`Kernel::mlock2`."]
    Mlock2 = "mlock2",
    #[doc = "`Kernel::munlock`."]
    Munlock = "munlock",
    #[doc = "`Kernel::mlockall`."]
    Mlockall = "mlockall",
    #[doc = "`Kernel::munlockall`."]
    Munlockall = "munlockall",
    #[doc = "`Kernel::mbind`."]
    Mbind = "mbind",
    #[doc = "`Kernel::set_mempolicy`."]
    SetMempolicy = "set_mempolicy",
    #[doc = "`Kernel::get_mempolicy`."]
    GetMempolicy = "get_mempolicy",
    #[doc = "`Kernel::move_pages`."]
    MovePages = "move_pages",
    #[doc = "`Kernel::pagemap_scan`."]
    PagemapScan = "pagemap_scan",
    #[doc = "`Kernel::default_huge_page`."]
    DefaultHugePage = "default_huge_page",
    #[doc = "`Kernel::memfd_create`."]
    MemfdCreate = "memfd_create",
    #[doc = "`Kernel::memfd_secret`."]
    MemfdSecret = "memfd_secret",
    #[doc = "`Kernel::ftruncate`."]
    Ftruncate = "ftruncate",
    #[doc = "`Kernel::fcntl`."]
    Fcntl = "fcntl",
    #[doc = "`Kernel::dup`."]
    Dup = "dup",
    #[doc = "`Kernel::dup_cloexec`."]
    DupCloexec = "dup_cloexec",
    #[doc = "`Kernel::kcmp_file`."]
    KcmpFile = "kcmp_file",
    #[doc = "`Kernel::close`."]
    Close = "close",
    #[doc = "`Kernel::eventfd2`."]
    Eventfd2 = "eventfd2",
    #[doc = "`Kernel::read`."]
    Read = "read",
    #[doc = "`Kernel::write`."]
    Write = "write",
    #[doc = "`Kernel::openat`."]
    Openat = "openat",
    #[doc = "`Kernel::clock_gettime`."]
    ClockGettime = "clock_gettime",
    #[doc = "`Kernel::getpid`."]
    Getpid = "getpid",
    #[doc = "`Kernel::getppid`."]
    Getppid = "getppid",
    #[doc = "`Kernel::gettid`."]
    Gettid = "gettid",
    #[doc = "`Kernel::getpgid`."]
    Getpgid = "getpgid",
    #[doc = "`Kernel::getpgrp`."]
    Getpgrp = "getpgrp",
    #[doc = "`Kernel::setpgid`."]
    Setpgid = "setpgid",
    #[doc = "`Kernel::pidfd_open`."]
    PidfdOpen = "pidfd_open",
    #[doc = "`Kernel::pidfd_open_thread`."]
    PidfdOpenThread = "pidfd_open_thread",
    #[doc = "`Kernel::sched_yield`."]
    SchedYield = "sched_yield",
    #[doc = "`Kernel::kill`."]
    Kill = "kill",
    #[doc = "`Kernel::prctl`."]
    Prctl = "prctl",
    #[doc = "`Kernel::pthread_self`."]
    PthreadSelf = "pthread_self",
    #[doc = "`Kernel::pthread_getattr_np`."]
    PthreadGetattrNp = "pthread_getattr_np",
    #[doc = "`Kernel::clone_vm`."]
    CloneVm = "clone_vm",
    #[doc = "`Kernel::wait4`."]
    Wait4 = "wait4",
    #[doc = "`Kernel::uname`."]
    Uname = "uname",
    #[doc = "`Kernel::getrlimit`."]
    Getrlimit = "getrlimit",
    #[doc = "`Kernel::setrlimit`."]
    Setrlimit = "setrlimit",
    #[doc = "`Kernel::geteuid`."]
    Geteuid = "geteuid",
    #[doc = "`Kernel::getuid`."]
    Getuid = "getuid",
    #[doc = "`Kernel::capget`."]
    Capget = "capget",
    #[doc = "`Kernel::sched_setaffinity`."]
    SchedSetaffinity = "sched_setaffinity",
    #[doc = "`Kernel::sched_getaffinity`."]
    SchedGetaffinity = "sched_getaffinity",
    #[doc = "`Kernel::sched_setscheduler`."]
    SchedSetscheduler = "sched_setscheduler",
    #[doc = "`Kernel::sched_getscheduler`."]
    SchedGetscheduler = "sched_getscheduler",
    #[doc = "`Kernel::sched_getcpu`."]
    SchedGetcpu = "sched_getcpu",
    #[doc = "`Kernel::setpriority`."]
    Setpriority = "setpriority",
    #[doc = "`Kernel::getrandom`."]
    Getrandom = "getrandom",
    #[doc = "`Kernel::iommufd_option`."]
    IommufdOption = "iommufd_option",
    #[doc = "`Kernel::iommufd_iova_ranges`."]
    IommufdIovaRanges = "iommufd_iova_ranges",
    #[doc = "`Kernel::iommufd_map`."]
    IommufdMap = "iommufd_map",
    #[doc = "`Kernel::iommufd_unmap`."]
    IommufdUnmap = "iommufd_unmap",
    #[doc = "`Kernel::dfl_port_dma_map`."]
    DflPortDmaMap = "dfl_port_dma_map",
    #[doc = "`Kernel::dfl_port_dma_unmap`."]
    DflPortDmaUnmap = "dfl_port_dma_unmap",
    #[doc = "`Kernel::socket`."]
    Socket = "socket",
    #[doc = "`Kernel::socketpair`."]
    Socketpair = "socketpair",
    #[doc = "`Kernel::bind`."]
    Bind = "bind",
    #[doc = "`Kernel::listen`."]
    Listen = "listen",
    #[doc = "`Kernel::accept4`."]
    Accept4 = "accept4",
    #[doc = "`Kernel::connect`."]
    Connect = "connect",
    #[doc = "`Kernel::sendto`."]
    Sendto = "sendto",
    #[doc = "`Kernel::recvfrom`."]
    Recvfrom = "recvfrom",
    #[doc = "`Kernel::send_fds`."]
    SendFds = "send_fds",
    #[doc = "`Kernel::recv_fds`."]
    RecvFds = "recv_fds",
    #[doc = "`Kernel::sendmsg`."]
    Sendmsg = "sendmsg",
    #[doc = "`Kernel::recvmsg`."]
    Recvmsg = "recvmsg",
    #[doc = "`Kernel::sendmmsg`."]
    Sendmmsg = "sendmmsg",
    #[doc = "`Kernel::recvmmsg`."]
    Recvmmsg = "recvmmsg",
    #[doc = "`Kernel::recv_errqueue`."]
    RecvErrqueue = "recv_errqueue",
    #[doc = "`Kernel::getifaddrs`."]
    Getifaddrs = "getifaddrs",
    #[doc = "`Kernel::if_nametoindex`."]
    IfNametoindex = "if_nametoindex",
    #[doc = "`Kernel::rtnl_getlink`."]
    RtnlGetlink = "rtnl_getlink",
    #[doc = "`Kernel::ethtool_drvinfo`."]
    EthtoolDrvinfo = "ethtool_drvinfo",
    #[doc = "`Kernel::ethtool_channels`."]
    EthtoolChannels = "ethtool_channels",
    #[doc = "`Kernel::ethtool_ringparam`."]
    EthtoolRingparam = "ethtool_ringparam",
    #[doc = "`Kernel::ethtool_ts_info`."]
    EthtoolTsInfo = "ethtool_ts_info",
    #[doc = "`Kernel::rdma_sys_get`."]
    RdmaSysGet = "rdma_sys_get",
    #[doc = "`Kernel::rdma_dev_get`."]
    RdmaDevGet = "rdma_dev_get",
    #[doc = "`Kernel::dcb_get`."]
    DcbGet = "dcb_get",
    #[doc = "`Kernel::phc_open`."]
    PhcOpen = "phc_open",
    #[doc = "`Kernel::phc_gettime`."]
    PhcGettime = "phc_gettime",
    #[doc = "`Kernel::phc_offset`."]
    PhcOffset = "phc_offset",
    #[doc = "`Kernel::getaddrinfo_a`."]
    GetaddrinfoA = "getaddrinfo_a",
    #[doc = "`Kernel::gai_suspend`."]
    GaiSuspend = "gai_suspend",
    #[doc = "`Kernel::gai_cancel`."]
    GaiCancel = "gai_cancel",
    #[doc = "`Kernel::getsockname`."]
    Getsockname = "getsockname",
    #[doc = "`Kernel::getpeername`."]
    Getpeername = "getpeername",
    #[doc = "`Kernel::shutdown`."]
    Shutdown = "shutdown",
    #[doc = "`Kernel::setsockopt`."]
    Setsockopt = "setsockopt",
    #[doc = "`Kernel::getsockopt`."]
    Getsockopt = "getsockopt",
    #[doc = "`Kernel::shm_open`."]
    ShmOpen = "shm_open",
    #[doc = "`Kernel::shm_unlink`."]
    ShmUnlink = "shm_unlink",
    #[doc = "`Kernel::fstat`."]
    Fstat = "fstat",
    #[doc = "`Kernel::fstatfs`."]
    Fstatfs = "fstatfs",
    #[doc = "`Kernel::pread`."]
    Pread = "pread",
    #[doc = "`Kernel::pwrite`."]
    Pwrite = "pwrite",
    #[doc = "`Kernel::preadv2`."]
    Preadv2 = "preadv2",
    #[doc = "`Kernel::pwritev2`."]
    Pwritev2 = "pwritev2",
    #[doc = "`Kernel::statx`."]
    Statx = "statx",
    #[doc = "`Kernel::fallocate`."]
    Fallocate = "fallocate",
    #[doc = "`Kernel::renameat2`."]
    Renameat2 = "renameat2",
    #[doc = "`Kernel::ioctl_getflags`."]
    IoctlGetflags = "ioctl_getflags",
    #[doc = "`Kernel::ioctl_get_encryption_policy`."]
    IoctlGetEncryptionPolicy = "ioctl_get_encryption_policy",
    #[doc = "`Kernel::ioctl_get_encryption_key_status`."]
    IoctlGetEncryptionKeyStatus = "ioctl_get_encryption_key_status",
    #[doc = "`Kernel::utimensat`."]
    Utimensat = "utimensat",
    #[doc = "`Kernel::sync_file_range`."]
    SyncFileRange = "sync_file_range",
    #[doc = "`Kernel::fsync`."]
    Fsync = "fsync",
    #[doc = "`Kernel::fdatasync`."]
    Fdatasync = "fdatasync",
    #[doc = "`Kernel::pidfd_spawn`."]
    PidfdSpawn = "pidfd_spawn",
    #[doc = "`Kernel::pidfd_getpid`."]
    PidfdGetpid = "pidfd_getpid",
    #[doc = "`Kernel::pipe2`."]
    Pipe2 = "pipe2",
    #[doc = "`Kernel::waitid`."]
    Waitid = "waitid",
    #[doc = "`Kernel::pidfd_get_info`."]
    PidfdGetInfo = "pidfd_get_info",
    #[doc = "`Kernel::pidfd_send_signal`."]
    PidfdSendSignal = "pidfd_send_signal",
    #[doc = "`Kernel::exit`."]
    Exit = "exit",
    #[doc = "`Kernel::sigaction`."]
    Sigaction = "sigaction",
    #[doc = "`Kernel::sigaltstack`."]
    Sigaltstack = "sigaltstack",
    #[doc = "`Kernel::pthread_sigmask`."]
    PthreadSigmask = "pthread_sigmask",
    #[doc = "`Kernel::killpg`."]
    Killpg = "killpg",
    #[doc = "`Kernel::tgkill`."]
    Tgkill = "tgkill",
    #[doc = "`Kernel::epoll_create1`."]
    EpollCreate1 = "epoll_create1",
    #[doc = "`Kernel::epoll_ctl`."]
    EpollCtl = "epoll_ctl",
    #[doc = "`Kernel::io_uring_setup`."]
    IoUringSetup = "io_uring_setup",
    #[doc = "`Kernel::io_uring_register`."]
    IoUringRegister = "io_uring_register",
    #[doc = "`Kernel::io_uring_register_memory`."]
    IoUringRegisterMemory = "io_uring_register_memory",
    #[doc = "`Kernel::nvme_ns_id`."]
    NvmeNsId = "nvme_ns_id",
    #[doc = "`Kernel::nvme_identify`."]
    NvmeIdentify = "nvme_identify",
    #[doc = "`io_uring_enter(2)`: `os.ring_submit` and `os.ring_unregister` (no wait), `os.ring_enter_by`, and a ring's drain at its drop."]
    IoUringEnter = "io_uring_enter",
    #[doc = "`epoll_pwait2(2)`: `os.poller_wait` (a zero timeout) and `os.poller_wait_by`."]
    EpollWait = "epoll_wait",
    #[doc = "`ppoll(2)`: `os.poll`, `os.poll_by`, `net.poll`, `net.poll_by`, the waits of `eventfd_read_by`, `eventfd_write_by`, `waitpid_wall_by`, the processes' `_by` calls and `signals.recv_by`, and a child's drop."]
    Ppoll = "ppoll",
    #[doc = "The wait `futex(FUTEX_WAIT)`: `futex_wait_by`, and a `wait_by` waiting while another thread reaps."]
    FutexWait = "futex_wait",
    #[doc = "A spin in real time: `spin_wait_by`, `spin_wait64_by`, `spin_until_by`."]
    Spin = "spin",
    #[doc = "A thread's start: `threads.spawn`, whose thread std starts (`clone3` inside `std::thread`)."]
    Clone3 = "clone3",
    #[doc = "A call of `StdFs` over `std::fs`: the whole-file and path calls and `open`."]
    StdFile = "std_file",
}

impl fmt::Display for RawCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
