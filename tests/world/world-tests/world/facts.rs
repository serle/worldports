//! The failures a call's row lists: those its system calls give, and none where it makes none.

use worldports::CallFacts;
use worldports_host::{RAW_CALLS, RawCall};

/// The names of the failures `entry` lists.
fn listed(entry: &str) -> Vec<&'static str> {
    CallFacts::system(entry).unwrap_or_else(|| panic!("`{entry}` has no row")).codes.iter().map(|(name, _)| *name).collect()
}

/// The failure a test most wants of each call is one it can ask for.
#[test]
fn a_row_lists_the_failure_its_manual_page_is_known_for() {
    for (entry, code) in [
        ("net.shutdown", "ENOTCONN"),
        ("net.peer_addr", "ENOTCONN"),
        ("net.peer_credentials", "ENODATA"),
        ("net.setsockopt", "ENOPROTOOPT"),
        ("net.socket_of", "ENOTSOCK"),
        ("os.pidfd_open", "ESRCH"),
        ("os.kcmp_file", "ESRCH"),
        ("os.mprotect", "EACCES"),
        ("os.msync", "EBUSY"),
        ("os.mmap_anon_at", "EEXIST"),
        ("os.mmap_file", "ENODEV"),
        ("os.add_seals", "EBUSY"),
        ("os.setpriority", "EACCES"),
        ("os.ring_setup", "EMFILE"),
        ("os.nvme_identify", "ENOTTY"),
        ("os.nvme_namespace", "ENOTTY"),
        ("os.iommufd_iova_ranges", "ENOENT"),
        ("os.iommufd_unmap", "ENOENT"),
        ("os.vfio_attach_iommufd", "ENOENT"),
        ("os.vfio_device_dma_buf", "ENOTTY"),
        ("os.vfio_unmask_irqs", "ENOTTY"),
        ("os.vfio_device_reset", "ENOTTY"),
        ("os.dfl_port_reset", "ETIMEDOUT"),
        ("fs.fallocate", "EOPNOTSUPP"),
        ("fs.set_len", "EFBIG"),
        ("shm.open", "ENFILE"),
        ("signals.sigaltstack", "ENOMEM"),
        ("processes.spawn", "ENOEXEC"),
    ] {
        assert!(listed(entry).contains(&code), "`{entry}` does not list {code}: {:?}", listed(entry));
    }
}

/// A row lists no failure its call never gives.
#[test]
fn a_row_lists_no_failure_of_another_kind_of_call() {
    for (entry, codes) in [
        ("os.mprotect", &["EAGAIN", "EIO", "EPERM"][..]),
        ("os.munmap", &["EAGAIN", "EIO", "EPERM"]),
        ("os.mmap_anon", &["EMFILE"]),
        ("os.kcmp_file", &["EMFILE", "ENFILE", "ENOMEM"]),
        ("os.pidfd_open", &["EBADF", "EPERM"]),
        ("os.fcntl_getfl", &["EMFILE", "ENFILE", "ENOMEM", "EBADF"]),
        ("os.uname", &["EPERM", "EINVAL", "ESRCH"]),
        ("os.umask", &["EPERM", "EINVAL", "ESRCH"]),
        ("os.poll", &["EINTR"]),
        ("shm.unlink", &["EEXIST", "EMFILE", "ENOSPC"]),
        ("signals.sigaction", &["EPERM", "ESRCH"]),
        ("net.unix_stream_pair", &["EADDRINUSE", "EADDRNOTAVAIL", "EACCES"]),
        ("processes.read", &["EPIPE"]),
        ("processes.wait", &["EINTR"]),
        ("processes.wait_by", &["EINTR"]),
        ("fs.fstat", &["ENOSPC", "EDQUOT"]),
        ("net.resolve_by", &["ENETUNREACH", "EAGAIN", "EIO"]),
    ] {
        let listed = listed(entry);
        let wrong: Vec<_> = codes.iter().filter(|c| listed.contains(c)).collect();
        assert!(wrong.is_empty(), "`{entry}` lists {wrong:?}");
    }
    assert!(!CallFacts::system("shm.unlink").expect("a row").moves_ownership, "an unlink hands nothing over");
}

/// A call that reaches no kernel method, and no call a kernel only admits, has no system call to
/// fail: its row lists no code.
#[test]
fn a_call_that_makes_no_system_call_lists_no_failure() {
    let listing: Vec<_> = RAW_CALLS
        .iter()
        .filter(|row| row.entry.contains('.') && row.calls.is_empty() && !listed(row.entry).is_empty())
        .map(|row| row.entry)
        .collect();
    assert!(listing.is_empty(), "{listing:?}");
}

/// The raw calls that open a descriptor: a file, a socket or another object the kernel counts
/// against both limits. Some keep it, some only ask through it and close it.
const OPENS: &[RawCall] = &[
    RawCall::MemfdCreate,
    RawCall::MemfdSecret,
    RawCall::Eventfd2,
    RawCall::Openat,
    RawCall::DevmemBindRx,
    RawCall::DevmemBindTx,
    RawCall::PidfdOpen,
    RawCall::PidfdOpenThread,
    RawCall::PidfdSpawn,
    RawCall::Pipe2,
    RawCall::EpollCreate1,
    RawCall::IoUringSetup,
    RawCall::ShmOpen,
    RawCall::Socket,
    RawCall::Socketpair,
    RawCall::Accept4,
    RawCall::Getifaddrs,
    RawCall::IfNametoindex,
    RawCall::RtnlGetlink,
    RawCall::EthtoolDrvinfo,
    RawCall::EthtoolChannels,
    RawCall::EthtoolRingSizes,
    RawCall::EthtoolTsInfo,
    RawCall::RdmaSysGet,
    RawCall::RdmaDevGet,
    RawCall::NetdevQueueGet,
    RawCall::NetdevQueues,
    RawCall::XdpFeaturesGet,
    RawCall::EthtoolRingsGet,
    RawCall::EthtoolFeaturesGet,
    RawCall::DevlinkPorts,
    RawCall::DevlinkEswitchMode,
    RawCall::DevlinkInfoGet,
    RawCall::DcbGet,
    RawCall::PhcOpen,
    RawCall::PagemapScan,
    RawCall::ProcmapQuery,
    RawCall::PthreadGetattrNp,
    RawCall::DmaBufExportSyncFile,
    RawCall::SyncFileMerge,
    RawCall::SyncobjHandleToFd,
    RawCall::UdmabufCreate,
    RawCall::UdmabufCreateList,
    RawCall::VfioDeviceDmaBuf,
];

/// The raw calls that take a descriptor number for a file already open: the per-process limit
/// can refuse them, the system-wide one cannot (`dup(2)`).
const NUMBERS: &[RawCall] = &[RawCall::Dup, RawCall::DupCloexec];

/// A call that opens a descriptor can be refused at either limit, and one that takes a number at
/// the process's: a test can ask for both. Not held to it: `RecvFds`, where the kernel cuts the
/// message short (`MSG_CTRUNC`) and answers no error; `DefaultHugePage` and the loader's read of
/// the process's mappings, whose failure to open is answered as "not known"; `os.adopt_fd` and
/// `os.adopt_fd_number`, whose one open is the read of the descriptor's kind, and a descriptor
/// whose kind could not be read is adopted all the same, unmarked.
#[test]
fn a_call_that_opens_a_descriptor_lists_the_failures_of_both_limits() {
    let mut missing = Vec::new();
    for row in RAW_CALLS.iter().filter(|row| row.entry.contains('.') && !["os.adopt_fd", "os.adopt_fd_number"].contains(&row.entry)) {
        let listed = listed(row.entry);
        let opens = row.calls.iter().any(|call| OPENS.contains(call));
        let numbers = row.calls.iter().any(|call| NUMBERS.contains(call));
        if (opens || numbers) && !listed.contains(&"EMFILE") {
            missing.push((row.entry, "EMFILE"));
        }
        if opens && !listed.contains(&"ENFILE") {
            missing.push((row.entry, "ENFILE"));
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
    assert!(
        listed("loader.open").contains(&"EMFILE") && listed("loader.open").contains(&"ENFILE"),
        "the linker opens the file it loads"
    );
}
