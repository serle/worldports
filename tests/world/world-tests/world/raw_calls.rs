//! The raw calls each typed call and each release makes, observed through a kernel that traces
//! every method, against the table `RAW_CALLS` publishes.

mod tracing;

use std::{collections::BTreeSet, sync::atomic::Ordering::Relaxed, thread};

use worldports_host::{Host, Kernel, Linux, Prctl, RAW_CALLS, RawCall};

use self::tracing::{RELEASE, Stopped, Tracing};
use crate::{alone, kernel::every_call, net::not_a_kernel_call};

/// The call methods that answer an `io::Result`, which [`Tracing`] can refuse.
const FAILABLE: [RawCall; 128] = [
    RawCall::Sigaction,
    RawCall::Sigaltstack,
    RawCall::PthreadSigmask,
    RawCall::Killpg,
    RawCall::Tgkill,
    RawCall::PidfdSpawn,
    RawCall::PidfdGetpid,
    RawCall::Pipe2,
    RawCall::Waitid,
    RawCall::PidfdGetInfo,
    RawCall::PidfdSendSignal,
    RawCall::Pread,
    RawCall::Pwrite,
    RawCall::Preadv2,
    RawCall::Pwritev2,
    RawCall::Statx,
    RawCall::Fallocate,
    RawCall::Renameat2,
    RawCall::IoctlGetflags,
    RawCall::IoctlGetEncryptionPolicy,
    RawCall::IoctlGetEncryptionKeyStatus,
    RawCall::Utimensat,
    RawCall::SyncFileRange,
    RawCall::Fsync,
    RawCall::Fdatasync,
    RawCall::Mmap,
    RawCall::Munmap,
    RawCall::Mprotect,
    RawCall::Madvise,
    RawCall::ProcessMadvise,
    RawCall::Msync,
    RawCall::Mseal,
    RawCall::Mincore,
    RawCall::Mlock,
    RawCall::Mlock2,
    RawCall::Munlock,
    RawCall::Mlockall,
    RawCall::Munlockall,
    RawCall::Mbind,
    RawCall::SetMempolicy,
    RawCall::GetMempolicy,
    RawCall::MovePages,
    RawCall::PagemapScan,
    RawCall::MemfdCreate,
    RawCall::MemfdSecret,
    RawCall::Ftruncate,
    RawCall::Fcntl,
    RawCall::Dup,
    RawCall::DupCloexec,
    RawCall::KcmpFile,
    RawCall::Close,
    RawCall::Eventfd2,
    RawCall::Read,
    RawCall::Write,
    RawCall::Openat,
    RawCall::Getpgid,
    RawCall::Setpgid,
    RawCall::PidfdOpen,
    RawCall::PidfdOpenThread,
    RawCall::Kill,
    RawCall::Prctl,
    RawCall::PthreadGetattrNp,
    RawCall::CloneVm,
    RawCall::Wait4,
    RawCall::Uname,
    RawCall::Getrlimit,
    RawCall::Setrlimit,
    RawCall::Capget,
    RawCall::SchedSetaffinity,
    RawCall::SchedGetaffinity,
    RawCall::SchedSetscheduler,
    RawCall::SchedGetscheduler,
    RawCall::SchedGetcpu,
    RawCall::Setpriority,
    RawCall::Getrandom,
    RawCall::EthtoolDrvinfo,
    RawCall::IommufdOption,
    RawCall::IommufdIovaRanges,
    RawCall::IommufdMap,
    RawCall::IommufdUnmap,
    RawCall::DflPortDmaMap,
    RawCall::DflPortDmaUnmap,
    RawCall::SendFds,
    RawCall::RecvFds,
    RawCall::Socket,
    RawCall::Socketpair,
    RawCall::Bind,
    RawCall::Listen,
    RawCall::Accept4,
    RawCall::Connect,
    RawCall::Sendto,
    RawCall::Recvfrom,
    RawCall::Sendmsg,
    RawCall::Recvmsg,
    RawCall::Sendmmsg,
    RawCall::Recvmmsg,
    RawCall::RecvErrqueue,
    RawCall::GetaddrinfoA,
    RawCall::GaiSuspend,
    RawCall::GaiCancel,
    RawCall::Getifaddrs,
    RawCall::IfNametoindex,
    RawCall::RtnlGetlink,
    RawCall::EthtoolChannels,
    RawCall::EthtoolRingparam,
    RawCall::EthtoolTsInfo,
    RawCall::RdmaSysGet,
    RawCall::RdmaDevGet,
    RawCall::DcbGet,
    RawCall::PhcOpen,
    RawCall::PhcGettime,
    RawCall::PhcOffset,
    RawCall::EpollCreate1,
    RawCall::EpollCtl,
    RawCall::IoUringSetup,
    RawCall::IoUringRegister,
    RawCall::IoUringRegisterMemory,
    RawCall::NvmeNsId,
    RawCall::NvmeIdentify,
    RawCall::Getsockname,
    RawCall::Getpeername,
    RawCall::Shutdown,
    RawCall::Setsockopt,
    RawCall::Getsockopt,
    RawCall::ShmOpen,
    RawCall::ShmUnlink,
    RawCall::Fstat,
    RawCall::Fstatfs,
];

/// The waits a kernel admits or refuses, the thread start, and `StdFs`'s calls over `std::fs`: no
/// method of `Kernel` makes them.
const WAITS: [RawCall; 7] = [
    RawCall::Ppoll,
    RawCall::EpollWait,
    RawCall::IoUringEnter,
    RawCall::FutexWait,
    RawCall::Spin,
    RawCall::Clone3,
    RawCall::StdFile,
];

/// The raw calls of a row that no test makes on this machine: a huge-page mapping's page size
/// for `mmap_anon_at`, the huge-page memfd of `shm.create`, the task look of a plain
/// `threads.join` of a thread that could not open its pidfd, and a card's clock, which the
/// loopback has none of. Of the processes part: the end of the process itself; a worker, which a
/// tracing kernel cannot start, and the exit information only a worker's wait reads; and the
/// reads of the world's own stdin of the kinds this run's stdin is not. Of the signals part: the
/// eventfd a slot gets on its first claim in the process, which an earlier run has made already.
/// Of the ring: the Identify page of a namespace, which only an NVMe device answers.
const UNSEEN: [(&str, RawCall); 25] = [
    ("os.nvme_namespace", RawCall::NvmeIdentify),
    ("processes.fork_worker_by", RawCall::Getrlimit),
    ("signals.subscribe", RawCall::Eventfd2),
    ("os.mmap_anon_at", RawCall::DefaultHugePage),
    ("shm.create", RawCall::MemfdCreate),
    ("threads.join", RawCall::Openat),
    ("net.phc_open", RawCall::PhcOpen),
    ("net.phc_gettime", RawCall::PhcGettime),
    ("net.phc_offset", RawCall::PhcOffset),
    ("processes.exit", RawCall::Exit),
    ("processes.fork_worker_by", RawCall::Close),
    ("processes.fork_worker_by", RawCall::Fcntl),
    ("processes.wait", RawCall::PidfdGetInfo),
    ("processes.wait_by", RawCall::PidfdGetInfo),
    ("processes.read", RawCall::Close),
    ("processes.read", RawCall::Openat),
    ("processes.read", RawCall::Recvfrom),
    ("processes.read_by", RawCall::Close),
    ("processes.read_by", RawCall::Openat),
    ("processes.read_by", RawCall::Read),
    ("processes.read_by", RawCall::Recvfrom),
    ("processes.stdin", RawCall::Close),
    ("processes.stdin", RawCall::DupCloexec),
    ("processes.stdin", RawCall::Openat),
    ("processes.stdin", RawCall::Fstatfs),
];

/// Every raw call `Linux` is asked for under a typed call is in that call's row, every one asked
/// for outside a typed call is a release's, and every row's call is seen (but [`UNSEEN`]).
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_table_lists_every_raw_call_linux_is_asked_for() {
    let k = Tracing::default();
    let w = Host::with_kernel(k.clone());
    every_call(&w);
    let seen = k.seen();
    let releases: BTreeSet<RawCall> = RAW_CALLS.iter().filter(|r| !r.entry.contains('.')).flat_map(|r| r.calls.iter().copied()).collect();
    for (by, calls) in &seen {
        let allowed: BTreeSet<RawCall> = if *by == RELEASE {
            releases.clone()
        } else {
            RAW_CALLS.iter().find(|r| r.entry == *by).unwrap_or_else(|| panic!("{by} has no row")).calls.iter().copied().collect()
        };
        let stray: Vec<_> = calls.difference(&allowed).collect();
        assert!(stray.is_empty(), "{by} made {stray:?}, not in its row");
    }
}

/// Runs [`every_call`] with `k` on a thread of its own (a fault's run ends in a panic, and the
/// thread-wide state a failed call leaves dies with the thread), then undoes the process-wide
/// state a failed call can leave set.
fn run(k: &Tracing) {
    let k = k.clone();
    let ended = thread::spawn(move || every_call(&Host::with_kernel(k))).join();
    if let Err(payload) = ended {
        assert!(payload.is::<Stopped>() || payload.downcast_ref::<String>().is_some() || payload.downcast_ref::<&str>().is_some());
    }
    let _ = Linux.munlockall();
    let _ = Linux.prctl(Prctl::SetThpDisable(false));
    let _ = Linux.prctl(Prctl::SetMemoryMerge(false));
}

/// Each typed call's error paths make only the calls of its row: for every method a row lists,
/// a run refuses that method the first time the typed call makes it, and the calls the typed
/// call made until it answered are checked against its row. With the plain run, every row's
/// call is then seen (but [`UNSEEN`]).
///
/// Runs only with its process to itself (see [`alone`]): a refused call can leave process-wide
/// state behind (a lock of all memory, a prctl), which the run undoes after, but not before a
/// sibling test sees it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_error_path_makes_only_the_calls_of_its_row() {
    if !alone() {
        return;
    }
    let plain = Tracing::default();
    run(&plain);
    let mut seen = plain.seen();
    let on_the_plain_path = seen.clone();
    let mut unreached = Vec::new();
    for row in RAW_CALLS.iter().filter(|r| r.entry.contains('.')) {
        for &method in row.calls {
            let k = Tracing::failing(row.entry, method);
            run(&k);
            if !k.fired.load(Relaxed) {
                unreached.push((row.entry, method));
                continue;
            }
            let made = k.seen().remove(row.entry).unwrap_or_default();
            let stray: Vec<_> = made.iter().filter(|c| !row.calls.contains(c)).collect();
            assert!(stray.is_empty(), "{} with {method} refused made {stray:?}, not in its row", row.entry);
            seen.entry(row.entry).or_default().extend(made);
        }
    }
    // A call made only once another has failed (`shm.create`'s `close`) is not refused itself.
    let failable_unreached: Vec<_> = unreached
        .iter()
        .filter(|p| !UNSEEN.contains(p) && FAILABLE.contains(&p.1) && on_the_plain_path.get(p.0).is_some_and(|m| m.contains(&p.1)))
        .collect();
    assert!(failable_unreached.is_empty(), "never reached to refuse: {failable_unreached:?}");
    for row in RAW_CALLS.iter().filter(|r| r.entry.contains('.')) {
        let made = seen.get(row.entry);
        for call in row.calls {
            let was = made.is_some_and(|m| m.contains(call)) || UNSEEN.contains(&(row.entry, *call));
            assert!(was, "{} lists {call}, never seen", row.entry);
        }
    }
}

/// The table has a row for every catalogue entry that reaches a kernel and none for one that
/// does not; `RawCall` names every method of `Kernel` and every wait, and [`Tracing`] overrides
/// every method.
#[test]
fn the_table_covers_the_catalogue_and_names_kernel_methods() {
    let rows: BTreeSet<&str> = RAW_CALLS.iter().map(|r| r.entry).collect();
    for e in catalogue() {
        assert_eq!(rows.contains(e), !not_a_kernel_call(e), "{e}");
    }
    let methods: BTreeSet<&str> = [
        include_str!("../../../../crates/worldports-host/src/kernel.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/memory_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/process_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/device_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/net_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/fact_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/file_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/spawn_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/signal_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/ring_rows.rs"),
    ]
    .into_iter()
    .flat_map(str::lines)
    .filter_map(|l| ["    unsafe fn ", "    fn ", "        unsafe fn ", "        fn "].iter().find_map(|p| l.strip_prefix(p)))
    .filter_map(|l| l.split('(').next())
    .collect();
    let hooks = ["admits_real", "floor", "enter", "leave", "leak", "hand_over", "for_worker"];
    let calls: BTreeSet<&str> = methods.iter().copied().filter(|m| !hooks.contains(m)).collect();
    let named: BTreeSet<&str> = RawCall::ALL.iter().filter(|c| !WAITS.contains(c)).map(|c| c.name()).collect();
    assert_eq!(calls, named, "`RawCall` names every call method of `Kernel`");
    let traced: BTreeSet<&str> = include_str!("raw_calls/tracing.rs")
        .lines()
        .skip_while(|l| !l.starts_with("unsafe impl Kernel for Tracing"))
        .take_while(|l| *l != "}")
        .filter_map(|l| l.strip_prefix("    unsafe fn ").or_else(|| l.strip_prefix("    fn ")))
        .filter_map(|l| l.split('(').next())
        .filter(|m| !hooks.contains(m))
        .collect();
    assert_eq!(traced, named, "`Tracing` overrides every call method");
    assert!(FAILABLE.iter().all(|c| named.contains(c.name())), "a failable call is a method");
}

/// The `os.`, `net.`, `shm.`, `random.`, `threads.`, `processes.` and `signals.` entries of the contract's catalogue, and the files part's kernel calls, read from its call lists.
pub(crate) fn catalogue() -> Vec<&'static str> {
    let sources = [
        include_str!("../../../../crates/worldports/src/world/site.rs"),
        include_str!("../../../../crates/worldports/src/world/site/net_calls.rs"),
        include_str!("../../../../crates/worldports/src/world/site/processes_calls.rs"),
        include_str!("../../../../crates/worldports/src/world/site/signals_calls.rs"),
    ];
    sources
        .iter()
        .flat_map(|source| source.split('"'))
        .filter(|s| {
            (s.starts_with("os.")
                || s.starts_with("net.")
                || s.starts_with("shm.")
                || s.starts_with("random.")
                || s.starts_with("threads.")
                || s.starts_with("processes.")
                || s.starts_with("signals.")
                || FS_KERNEL_CALLS.contains(s))
                && s[s.find('.').unwrap_or(0) + 1..].bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .collect()
}

/// The files part's calls that reach its kernel: its storage calls, the descriptor facts, the
/// length and the syncs. Its whole-file and path calls are `std::fs`'s, outside any kernel.
const FS_KERNEL_CALLS: [&str; 17] = [
    "fs.read_at",
    "fs.write_at",
    "fs.read_at_with",
    "fs.write_at_with",
    "fs.rename_at",
    "fs.file_flags",
    "fs.encryption_policy",
    "fs.encryption_key_status",
    "fs.set_times",
    "fs.sync_file_range",
    "fs.statx",
    "fs.fallocate",
    "fs.fstat",
    "fs.fstatfs",
    "fs.set_len",
    "fs.sync_all",
    "fs.sync_data",
];
