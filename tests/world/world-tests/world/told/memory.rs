//! Every memory call of the system calls part, and every call of the shared-memory part, each made
//! once at a site.

use std::{
    os::fd::OwnedFd,
    process,
    sync::atomic::{AtomicU32, Ordering},
};

use worldports::{
    Advice, DiscardAdvice, Leak, MapFlags, Mapping, MbindFlags, MemPolicy, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, PageSize, ProcessAdvice, Prot, Seals, World,
    conformance::Breach, os_calls, prelude::*, shm_calls,
};

use worldports_host::Host;

use super::{Lines, told};

const PAGE: usize = 4096;

/// Maps a run, advises, locks and scans it, and hands it back in parts; its answer is the lines the
/// calls were made on. What a call answers does not matter: a refused one is told all the same.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn memory<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let m = told!(lines, w, os_calls::MmapAnon, mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE)).expect("mmap_anon");
    let at = m.as_ptr().addr();
    let _ = told!(lines, w, os_calls::MmapAnonAt, mmap_anon_at(0x7e00_0000_0000, PAGE, Prot::READ_WRITE, MapFlags::PRIVATE));
    let _ = told!(lines, w, os_calls::Mprotect, mprotect(&m, 0..PAGE, Prot::READ_WRITE));
    let _ = told!(lines, w, os_calls::Msync, msync(&m, 0..PAGE, MsyncFlags::ASYNC));
    let _ = told!(lines, w, os_calls::Madvise, madvise(&m, 0..PAGE, Advice::WillNeed));
    let _ = told!(lines, w, os_calls::MadvisePopulate, madvise_populate(&m, 0..PAGE, true));
    let _ = told!(lines, w, os_calls::MadviseHugepage, madvise_hugepage(&m, 0..4 * PAGE, false));
    let _ = told!(lines, w, os_calls::MadviseCollapse, madvise_collapse(&m, 0..4 * PAGE));
    let _ = told!(lines, w, os_calls::MadviseGuardInstall, madvise_guard_install(&m, 3 * PAGE..4 * PAGE));
    let _ = told!(lines, w, os_calls::Mincore, mincore(&m, 0..PAGE, &mut [0; 1]));
    let _ = told!(lines, w, os_calls::PagemapScan, pagemap_scan(&m, 0..PAGE, &Default::default()));
    let _ = told!(lines, w, os_calls::PagemapScanAddresses, pagemap_scan_addresses(at..at + PAGE, &Default::default()));
    let _ = told!(lines, w, os_calls::ProcmapQuery, procmap_query(at));

    let _ = told!(lines, w, os_calls::Mlock, mlock(&m, 0..PAGE));
    let _ = told!(lines, w, os_calls::Mlock2, mlock2(&m, PAGE..2 * PAGE, true));
    let _ = told!(lines, w, os_calls::Munlock, munlock(&m, 0..2 * PAGE));
    // The whole-process lock is undone at once, whether or not it was granted.
    let _ = told!(lines, w, os_calls::Mlockall, mlockall(MlockAllFlags::FUTURE | MlockAllFlags::ONFAULT));
    let _ = told!(lines, w, os_calls::Munlockall, munlockall());
    let _ = told!(lines, w, os_calls::Mbind, mbind(&m, 0..PAGE, MemPolicy::Default, &NodeMask::default(), MbindFlags::empty()));
    let _ = told!(lines, w, os_calls::SetMempolicy, set_mempolicy(MemPolicy::Default, Default::default(), &NodeMask::default()));
    let _ = told!(lines, w, os_calls::GetMempolicy, get_mempolicy());
    let _ = told!(lines, w, os_calls::MovePages, move_pages(None, &[at], None, &mut [-1; 1], MoveFlags::empty()));

    let me = w.os().pidfd_open(w.os().getpid()).expect("pidfd_open");
    let _ = told!(lines, w, os_calls::ProcessMadvise, process_madvise(&me, &[(at, PAGE)], ProcessAdvice::Cold));
    // SAFETY: page 0 of `m` is this program's own, and no reference points into it; dropped, it
    // reads as zeros.
    let _ = unsafe { told!(lines, w, os_calls::ProcessMadviseDiscard, process_madvise_discard(&me, &[(at, PAGE)], DiscardAdvice::DontNeed)) };

    let fd = told!(lines, w, os_calls::MemfdCreate, memfd_create(c"told-once", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)).expect("memfd_create");
    w.fs().set_len(&fd, 2 * PAGE as u64).expect("set_len");
    let _ = told!(lines, w, os_calls::MmapFile, mmap_file(&fd, 0, 2 * PAGE, Prot::READ_WRITE, MapFlags::SHARED));
    let _ = told!(lines, w, os_calls::AddSeals, add_seals(&fd, Seals::SHRINK | Seals::GROW));
    let _ = told!(lines, w, os_calls::GetSeals, get_seals(&fd));
    let _ = told!(lines, w, os_calls::MemfdSecret, memfd_secret());
    let _ = told!(lines, w, os_calls::UdmabufCreate, udmabuf_create(&fd, 0..PAGE));
    let _ = told!(lines, w, os_calls::UdmabufCreateList, udmabuf_create_list(&[(&fd, 0..PAGE)]));
    let _ = told!(lines, w, os_calls::UdmabufLimits, udmabuf_limits());
    let outside = OwnedFd::from(std::fs::File::open("/dev/null").expect("/dev/null"));
    let _ = told!(lines, w, os_calls::AdoptFd, adopt_fd(outside));
    let reservation = w.os().mmap_anon(4 * PAGE, Prot::NONE, MapFlags::PRIVATE).expect("a reservation");
    let _ = told!(lines, w, os_calls::MmapFixed, mmap_fixed(reservation, PAGE..3 * PAGE, &fd, 0, Prot::READ, MapFlags::SHARED));

    // The run goes back in three parts: its middle, then its two ends together (refused, since a
    // hole lies between them, and so dropped).
    let parts = told!(lines, w, os_calls::Munmap, munmap(m, PAGE..2 * PAGE)).map_err(|e| e.error).expect("munmap");
    let ends: Vec<_> = parts.head.into_iter().chain(parts.tail).collect();
    assert_eq!(ends.iter().map(Mapping::len).sum::<usize>(), 3 * PAGE);
    let _ = told!(lines, w, os_calls::MunmapAdjacent, munmap_adjacent(ends));

    // A sealed run cannot be unmapped: it is kept for the process on purpose.
    let sealed = w.os().mmap_anon(PAGE, Prot::READ, MapFlags::PRIVATE).expect("mmap_anon");
    let _ = told!(lines, w, os_calls::Mseal, mseal(&sealed, 0..PAGE));
    sealed.leak();
    Ok(lines.text())
}

/// Takes a region's name off the machine when dropped: a world that refuses the program's own
/// unlink, or stops the program before it, must not leave the name behind.
struct Unnamed<'a>(&'a str);
impl Drop for Unnamed<'_> {
    fn drop(&mut self) {
        let _ = Host.shm().unlink(self.0);
    }
}

/// Creates, opens and unlinks a shared-memory region; its answer is the lines the calls were made
/// on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn shared<W: World>(w: W, _: &str) -> Result<String, Breach> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let (w, lines) = (&w, &mut Lines::default());
    let name = format!("worldports-told-{}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let _unnamed = Unnamed(&name);
    let _ = told!(lines, w, shm_calls::Create, create(&name, PAGE, PageSize::Base));
    let _ = told!(lines, w, shm_calls::Open, open(&name));
    let _ = told!(lines, w, shm_calls::Unlink, unlink(&name));
    Ok(lines.text())
}
