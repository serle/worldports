//! The contract writes Linux's numbers as literals, so it needs no libc: each is pinned here
//! against libc's, which the host passes to the kernel.
//!
//! Doors: none; these pin the contract's values.

use worldports::{
    Advice, DiscardAdvice, FallocateFlags, FlockOp, GetrandomFlags, LoadFlags, MapFlags, MemfdFlags, MlockAllFlags, MsyncFlags, PollFlags, ProcessAdvice, Prot, RlimitResource, SchedPolicy, Seals,
    Signal, StatFlags, StatxMask, UnlinkFlags, XattrFlags, makedev,
};

#[test]
fn every_flag_is_linuxs_value() {
    assert_eq!(UnlinkFlags::REMOVE_DIR.bits(), libc::AT_REMOVEDIR, "UnlinkFlags::REMOVE_DIR");
    assert_eq!(StatFlags::SYMLINK_NOFOLLOW.bits(), libc::AT_SYMLINK_NOFOLLOW, "StatFlags::SYMLINK_NOFOLLOW");
    assert_eq!(StatFlags::EMPTY_PATH.bits(), libc::AT_EMPTY_PATH, "StatFlags::EMPTY_PATH");
    assert_eq!(StatxMask::MODE.bits(), libc::STATX_TYPE | libc::STATX_MODE, "StatxMask::MODE");
    assert_eq!(StatxMask::NLINK.bits(), libc::STATX_NLINK, "StatxMask::NLINK");
    assert_eq!(StatxMask::INO.bits(), libc::STATX_INO, "StatxMask::INO");
    assert_eq!(StatxMask::SIZE.bits(), libc::STATX_SIZE, "StatxMask::SIZE");
    assert_eq!(StatxMask::BLOCKS.bits(), libc::STATX_BLOCKS, "StatxMask::BLOCKS");
    assert_eq!(StatxMask::BASIC_STATS.bits(), libc::STATX_BASIC_STATS, "StatxMask::BASIC_STATS");
    assert_eq!(StatxMask::MNT_ID.bits(), libc::STATX_MNT_ID, "StatxMask::MNT_ID");
    assert_eq!(StatxMask::MNT_ID_UNIQUE.bits(), libc::STATX_MNT_ID_UNIQUE, "StatxMask::MNT_ID_UNIQUE");
    assert_eq!(FallocateFlags::KEEP_SIZE.bits(), libc::FALLOC_FL_KEEP_SIZE, "FallocateFlags::KEEP_SIZE");
    assert_eq!(FallocateFlags::PUNCH_HOLE.bits(), libc::FALLOC_FL_PUNCH_HOLE, "FallocateFlags::PUNCH_HOLE");
    assert_eq!(FallocateFlags::ZERO_RANGE.bits(), libc::FALLOC_FL_ZERO_RANGE, "FallocateFlags::ZERO_RANGE");
    assert_eq!(XattrFlags::CREATE.bits(), libc::XATTR_CREATE, "XattrFlags::CREATE");
    assert_eq!(XattrFlags::REPLACE.bits(), libc::XATTR_REPLACE, "XattrFlags::REPLACE");
    assert_eq!(FlockOp::SHARED.bits(), libc::LOCK_SH, "FlockOp::SHARED");
    assert_eq!(FlockOp::EXCLUSIVE.bits(), libc::LOCK_EX, "FlockOp::EXCLUSIVE");
    assert_eq!(FlockOp::UNLOCK.bits(), libc::LOCK_UN, "FlockOp::UNLOCK");
    assert_eq!(FlockOp::NONBLOCK.bits(), libc::LOCK_NB, "FlockOp::NONBLOCK");
    assert_eq!(LoadFlags::NOW.bits(), libc::RTLD_NOW, "LoadFlags::NOW");
    assert_eq!(LoadFlags::LAZY.bits(), libc::RTLD_LAZY, "LoadFlags::LAZY");
    assert_eq!(LoadFlags::LOCAL.bits(), libc::RTLD_LOCAL, "LoadFlags::LOCAL");
    assert_eq!(LoadFlags::GLOBAL.bits(), libc::RTLD_GLOBAL, "LoadFlags::GLOBAL");
    assert_eq!(LoadFlags::NODELETE.bits(), libc::RTLD_NODELETE, "LoadFlags::NODELETE");
    assert_eq!(LoadFlags::DEEPBIND.bits(), libc::RTLD_DEEPBIND, "LoadFlags::DEEPBIND");
    assert_eq!(Prot::NONE.bits(), libc::PROT_NONE, "Prot::NONE");
    assert_eq!(Prot::READ.bits(), libc::PROT_READ, "Prot::READ");
    assert_eq!(Prot::WRITE.bits(), libc::PROT_WRITE, "Prot::WRITE");
    assert_eq!(Prot::READ_WRITE.bits(), libc::PROT_READ | libc::PROT_WRITE, "Prot::READ_WRITE");
    assert_eq!(Prot::EXEC.bits(), libc::PROT_EXEC, "Prot::EXEC");
    assert_eq!(MapFlags::SHARED.bits(), libc::MAP_SHARED, "MapFlags::SHARED");
    assert_eq!(MapFlags::PRIVATE.bits(), libc::MAP_PRIVATE, "MapFlags::PRIVATE");
    assert_eq!(MapFlags::HUGETLB.bits(), libc::MAP_HUGETLB, "MapFlags::HUGETLB");
    assert_eq!(MapFlags::NORESERVE.bits(), libc::MAP_NORESERVE, "MapFlags::NORESERVE");
    assert_eq!(MapFlags::STACK.bits(), libc::MAP_STACK, "MapFlags::STACK");
    assert_eq!(MapFlags::POPULATE.bits(), libc::MAP_POPULATE, "MapFlags::POPULATE");
    assert_eq!(MsyncFlags::SYNC.bits(), libc::MS_SYNC, "MsyncFlags::SYNC");
    assert_eq!(MsyncFlags::ASYNC.bits(), libc::MS_ASYNC, "MsyncFlags::ASYNC");
    assert_eq!(MsyncFlags::INVALIDATE.bits(), libc::MS_INVALIDATE, "MsyncFlags::INVALIDATE");
    assert_eq!(MlockAllFlags::CURRENT.bits(), libc::MCL_CURRENT, "MlockAllFlags::CURRENT");
    assert_eq!(MlockAllFlags::FUTURE.bits(), libc::MCL_FUTURE, "MlockAllFlags::FUTURE");
    assert_eq!(MlockAllFlags::ONFAULT.bits(), libc::MCL_ONFAULT, "MlockAllFlags::ONFAULT");
    assert_eq!(Seals::SEAL.bits(), libc::F_SEAL_SEAL, "Seals::SEAL");
    assert_eq!(Seals::SHRINK.bits(), libc::F_SEAL_SHRINK, "Seals::SHRINK");
    assert_eq!(Seals::GROW.bits(), libc::F_SEAL_GROW, "Seals::GROW");
    assert_eq!(Seals::WRITE.bits(), libc::F_SEAL_WRITE, "Seals::WRITE");
    assert_eq!(Seals::FUTURE_WRITE.bits(), libc::F_SEAL_FUTURE_WRITE, "Seals::FUTURE_WRITE");
    assert_eq!(MemfdFlags::CLOEXEC.bits(), libc::MFD_CLOEXEC, "MemfdFlags::CLOEXEC");
    assert_eq!(MemfdFlags::ALLOW_SEALING.bits(), libc::MFD_ALLOW_SEALING, "MemfdFlags::ALLOW_SEALING");
    assert_eq!(MemfdFlags::HUGETLB.bits(), libc::MFD_HUGETLB, "MemfdFlags::HUGETLB");
    assert_eq!(GetrandomFlags::NONBLOCK.bits(), libc::GRND_NONBLOCK, "GetrandomFlags::NONBLOCK");
    assert_eq!(GetrandomFlags::RANDOM.bits(), libc::GRND_RANDOM, "GetrandomFlags::RANDOM");
    assert_eq!(PollFlags::IN.bits(), libc::POLLIN, "PollFlags::IN");
    assert_eq!(PollFlags::PRI.bits(), libc::POLLPRI, "PollFlags::PRI");
    assert_eq!(PollFlags::OUT.bits(), libc::POLLOUT, "PollFlags::OUT");
    assert_eq!(PollFlags::RDHUP.bits(), libc::POLLRDHUP, "PollFlags::RDHUP");
    assert_eq!(PollFlags::ERR.bits(), libc::POLLERR, "PollFlags::ERR");
    assert_eq!(PollFlags::HUP.bits(), libc::POLLHUP, "PollFlags::HUP");
    assert_eq!(PollFlags::NVAL.bits(), libc::POLLNVAL, "PollFlags::NVAL");
}

#[test]
fn every_advice_is_linuxs_value() {
    let advice = [
        (Advice::Normal, libc::MADV_NORMAL),
        (Advice::Random, libc::MADV_RANDOM),
        (Advice::Sequential, libc::MADV_SEQUENTIAL),
        (Advice::WillNeed, libc::MADV_WILLNEED),
        (Advice::DontNeed, libc::MADV_DONTNEED),
        (Advice::DontNeedLocked, libc::MADV_DONTNEED_LOCKED),
        (Advice::Free, libc::MADV_FREE),
        (Advice::Remove, libc::MADV_REMOVE),
        (Advice::DontFork, libc::MADV_DONTFORK),
        (Advice::DoFork, libc::MADV_DOFORK),
        (Advice::WipeOnFork, libc::MADV_WIPEONFORK),
        (Advice::KeepOnFork, libc::MADV_KEEPONFORK),
        (Advice::DontDump, libc::MADV_DONTDUMP),
        (Advice::DoDump, libc::MADV_DODUMP),
        (Advice::Mergeable, libc::MADV_MERGEABLE),
        (Advice::Unmergeable, libc::MADV_UNMERGEABLE),
        (Advice::NoHugePage, libc::MADV_NOHUGEPAGE),
        (Advice::Cold, libc::MADV_COLD),
        (Advice::PageOut, libc::MADV_PAGEOUT),
        // libc names no `MADV_GUARD_REMOVE`: `include/uapi/asm-generic/mman-common.h` gives 103.
        (Advice::GuardRemove, 103),
    ];
    for (a, v) in advice {
        assert_eq!(a.bits(), v, "{a:?}");
    }
    let process = [
        (ProcessAdvice::WillNeed, libc::MADV_WILLNEED),
        (ProcessAdvice::Cold, libc::MADV_COLD),
        (ProcessAdvice::PageOut, libc::MADV_PAGEOUT),
        (ProcessAdvice::Collapse, libc::MADV_COLLAPSE),
    ];
    for (a, v) in process {
        assert_eq!(a.bits(), v, "{a:?}");
    }
    let discard = [
        (DiscardAdvice::DontNeed, libc::MADV_DONTNEED),
        (DiscardAdvice::DontNeedLocked, libc::MADV_DONTNEED_LOCKED),
        (DiscardAdvice::Free, libc::MADV_FREE),
        (DiscardAdvice::Remove, libc::MADV_REMOVE),
    ];
    for (a, v) in discard {
        assert_eq!(a.bits(), v, "{a:?}");
    }
}

#[test]
fn every_policy_limit_and_signal_is_linuxs_value() {
    let policies = [
        (SchedPolicy::Other, libc::SCHED_OTHER),
        (SchedPolicy::Fifo, libc::SCHED_FIFO),
        (SchedPolicy::RoundRobin, libc::SCHED_RR),
        (SchedPolicy::Batch, libc::SCHED_BATCH),
        (SchedPolicy::Idle, libc::SCHED_IDLE),
    ];
    for (p, v) in policies {
        assert_eq!(p.bits(), v, "{p:?}");
        assert_eq!(SchedPolicy::from_bits(v | libc::SCHED_RESET_ON_FORK), Some(p), "{p:?} read back with SCHED_RESET_ON_FORK");
    }
    let limits = [
        (RlimitResource::Memlock, libc::RLIMIT_MEMLOCK),
        (RlimitResource::Rtprio, libc::RLIMIT_RTPRIO),
        (RlimitResource::Nice, libc::RLIMIT_NICE),
        (RlimitResource::Stack, libc::RLIMIT_STACK),
        (RlimitResource::Nofile, libc::RLIMIT_NOFILE),
        (RlimitResource::As, libc::RLIMIT_AS),
        (RlimitResource::Core, libc::RLIMIT_CORE),
    ];
    for (r, v) in limits {
        assert_eq!(r.bits(), v, "{r:?}");
    }
    let signals = [
        (Signal::KILL, libc::SIGKILL),
        (Signal::TERM, libc::SIGTERM),
        (Signal::STOP, libc::SIGSTOP),
        (Signal::CONT, libc::SIGCONT),
        (Signal::BUS, libc::SIGBUS),
        (Signal::SEGV, libc::SIGSEGV),
        (Signal::USR1, libc::SIGUSR1),
        (Signal::USR2, libc::SIGUSR2),
        (Signal::CHLD, libc::SIGCHLD),
    ];
    for (s, v) in signals {
        assert_eq!(s.raw(), v, "{s:?}");
    }
    for stop in [libc::SIGSTOP, libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
        assert!(Signal::from_raw(stop).stops(), "{stop}");
    }
}

#[test]
fn huge_page_sizes_and_device_numbers_are_linuxs_encoding() {
    let two_mib = MapFlags::PRIVATE.huge_shift(21);
    assert_eq!(two_mib.bits(), libc::MAP_PRIVATE | libc::MAP_HUGETLB | (21 << libc::MAP_HUGE_SHIFT));
    assert_eq!(two_mib.huge_page(4096), Some(2 << 20));
    let one_gib = MemfdFlags::CLOEXEC.huge_shift(30);
    assert_eq!(one_gib.bits(), libc::MFD_CLOEXEC | libc::MFD_HUGETLB | (30 << libc::MFD_HUGE_SHIFT));
    assert_eq!(LoadFlags::standard().bits(), libc::RTLD_NOW | libc::RTLD_LOCAL);
    for (major, minor) in [(0, 0), (8, 1), (259, 0x1_0002), (0xffff_ffff, 0xffff_ffff)] {
        assert_eq!(makedev(major, minor), libc::makedev(major, minor), "{major}:{minor}");
    }
}
