//! The raw calls each typed call and each release makes, observed through a kernel that traces
//! every method, against the table `RAW_CALLS` publishes.

mod tracing;

use std::{collections::BTreeSet, sync::atomic::Ordering::Relaxed, thread};

use worldports_host::{Host, Kernel, Linux, Prctl, RAW_CALLS, RawCall};

use self::tracing::{RELEASE, Stopped, Tracing};
use crate::{
    alone,
    kernel::{NOT_KERNEL_CALLS, catalogue, every_call},
};

/// The call methods that answer an `io::Result`, which [`Tracing`] can refuse.
const FAILABLE: [RawCall; 79] = [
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
    RawCall::UnixPair,
    RawCall::UnixBind,
    RawCall::UnixConnect,
    RawCall::UnixAccept,
    RawCall::SendFds,
    RawCall::RecvFds,
    RawCall::ShmOpen,
    RawCall::ShmUnlink,
    RawCall::Fstat,
    RawCall::Fstatfs,
];

/// The waits a kernel admits or refuses, the thread start, and `StdFs`'s calls over `std::fs`: no
/// method of `Kernel` makes them.
const WAITS: [RawCall; 5] = [RawCall::Ppoll, RawCall::FutexWait, RawCall::Spin, RawCall::Clone3, RawCall::StdFile];

/// The raw calls of a row that no test makes on this machine: a huge-page mapping's page size
/// for `mmap_anon_at`, the huge-page memfd of `shm.create`, and the task look of a plain
/// `threads.join` of a thread that could not open its pidfd.
const UNSEEN: [(&str, RawCall); 3] = [("os.mmap_anon_at", RawCall::DefaultHugePage), ("shm.create", RawCall::MemfdCreate), ("threads.join", RawCall::Openat)];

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
        assert_eq!(rows.contains(e), !NOT_KERNEL_CALLS.contains(&e), "{e}");
    }
    let methods: BTreeSet<&str> = [
        include_str!("../../../../crates/worldports-host/src/kernel.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/memory_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/process_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/device_rows.rs"),
        include_str!("../../../../crates/worldports-host/src/kernel/file_rows.rs"),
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
