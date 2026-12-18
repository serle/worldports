//! Conformance of the memory calls: each case runs one check through a world and returns its
//! answers, so a simulator can be held to `Host`'s. Here every case runs on `Host` and on
//! `parts! {}`, which must answer alike, and pins what Linux promises.

use std::{
    io::{self, Write as _},
    os::fd::{AsFd, AsRawFd, BorrowedFd},
};

use worldports::{
    Advice, AsDescriptor, DiscardAdvice, FdOf, HandBackError, Leak, MapFlags, Mapping, MbindFlags, MemPolicy, MemfdFlags, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, ProcessAdvice, Prot, Seals,
    World, prelude::*,
};
use worldports_host::{Host, parts};

use crate::{alike, alone, kernel::counted, shape};

const PAGE: usize = 4096;

/// Maps, writes, protects, advises, syncs and unmaps a private and a shared run.
pub(crate) fn mappings<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let mut out = vec![];
    let m = os.mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // SAFETY: the run is 4 pages, readable and writable, and this test holds it alone.
    unsafe { m.as_ptr().write_bytes(7, 4 * PAGE) };
    out.push(format!("len {}", m.len()));
    out.push(format!("mprotect {}", shape(&os.mprotect(&m, 0..PAGE, Prot::READ))));
    out.push(format!("mprotect outside {}", shape(&os.mprotect(&m, 0..8 * PAGE, Prot::READ))));
    out.push(format!("madvise {}", shape(&os.madvise(&m, PAGE..2 * PAGE, Advice::WillNeed))));
    out.push(format!("populate {}", shape(&os.madvise_populate(&m, 2 * PAGE..3 * PAGE, true))));
    out.push(format!("hugepage {}", shape(&os.madvise_hugepage(&m, 0..4 * PAGE, false))));
    let mut vec = [0u8; 4];
    out.push(format!("mincore {}", shape(&os.mincore(&m, 0..4 * PAGE, &mut vec))));
    out.push(format!("resident {}", vec[2] & 1));
    out.push(format!("msync {}", shape(&os.msync(&m, 0..PAGE, MsyncFlags::ASYNC))));
    match os.munmap(m, PAGE..2 * PAGE) {
        Ok(u) => {
            out.push(format!("head {:?} tail {:?}", u.head.as_ref().map(Mapping::len), u.tail.as_ref().map(Mapping::len)));
            match (u.head, u.tail) {
                (Some(h), Some(t)) => {
                    let gap = os.munmap_adjacent(vec![h, t]);
                    out.push(format!(
                        "adjacent across a hole {}",
                        gap.as_ref()
                            .map_or_else(|HandBackError { error: e, .. }| format!("errno {}", e.raw_os_error().unwrap_or(-1)), |()| "ok".to_owned())
                    ));
                }
                _ => out.push("no halves".to_owned()),
            }
        }
        Err(HandBackError { error: e, .. }) => out.push(format!("munmap {e}")),
    }
    out
}

/// Doors: `os.mmap_anon`, `os.mprotect`, `os.madvise`, `os.madvise_populate`, `os.madvise_hugepage`, `os.mincore`, `os.msync`, `os.munmap`, `os.munmap_adjacent`.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support calls to mmap/mprotect with protections other than PROT_READ|PROT_WRITE")]
fn mappings_answer_alike() {
    alike(&mappings(&Host), &mappings(&parts! {}));
    alike(&mappings(&Host), &mappings(&counted()));
}

/// A file mapped shared, written through the mapping, synced, read back through the file; a run
/// mapped `MAP_FIXED` into a reservation the caller owns.
pub(crate) fn files<W: World>(w: &W) -> Vec<String>
where
    FdOf<W>: AsFd,
{
    let os = w.os();
    let mut out = vec![];
    let fd = os.memfd_create(c"conformance", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING).expect("memfd_create");
    w.fs().set_len(&fd, 2 * PAGE as u64).expect("a memfd sized through the files part");
    let m = os.mmap_file(&fd, 0, 2 * PAGE, Prot::READ_WRITE, MapFlags::SHARED).expect("mmap_file");
    // SAFETY: the mapping is 2 pages, writable, held by this test alone.
    unsafe { m.as_ptr().write(0x5a) };
    out.push(format!("msync {}", shape(&os.msync(&m, 0..PAGE, MsyncFlags::SYNC))));
    let mut b = [0u8; 1];
    // SAFETY: a plain pread of one byte into a local buffer, on a descriptor this test owns.
    let n = unsafe { libc::pread(fd.as_fd().as_raw_fd(), b.as_mut_ptr().cast(), 1, 0) };
    out.push(format!("read back {n} {:#x}", b[0]));
    out.push(format!("seal {}", shape(&os.add_seals(&fd, Seals::SHRINK | Seals::GROW))));
    out.push(format!("seals {:?}", os.get_seals(&fd).map(|s| s.contains(Seals::GROW))));
    let reservation = os.mmap_anon(4 * PAGE, Prot::NONE, MapFlags::PRIVATE).expect("a reservation");
    match os.mmap_fixed(reservation, PAGE..3 * PAGE, &fd, 0, Prot::READ, MapFlags::SHARED) {
        Ok(r) => {
            let at = r.as_ptr().wrapping_add(PAGE);
            // SAFETY: page 1 of the reservation now maps page 0 of the file, readable.
            let byte = unsafe { at.read() };
            out.push(format!("fixed reads {byte:#x}"));
        }
        Err(HandBackError { error: e, .. }) => out.push(format!("mmap_fixed {e}")),
    }
    drop(m);
    drop(fd);
    out
}

/// Doors: `os.memfd_create`, `fs.set_len`, `os.mmap_file`, `os.msync`, `os.add_seals`, `os.get_seals`, `os.mmap_fixed`.
#[test]
#[cfg_attr(miri, ignore = "`memfd_create` is a foreign call Miri cannot make")]
fn file_mappings_answer_alike() {
    alike(&files(&Host), &files(&parts! {}));
    alike(&files(&Host), &files(&counted()));
}

/// Locking and NUMA policy: answers this host and the model's default machine (one node, an
/// 8 MiB `RLIMIT_MEMLOCK`) give alike for a small run.
pub(crate) fn policy<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let mut out = vec![];
    let m = os.mmap_anon(2 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    out.push(format!("mlock {}", shape(&os.mlock(&m, 0..PAGE))));
    out.push(format!("mlock2 {}", shape(&os.mlock2(&m, PAGE..2 * PAGE, true))));
    out.push(format!("munlock {}", shape(&os.munlock(&m, 0..2 * PAGE))));
    out.push(format!("mlockall future {}", shape(&os.mlockall(MlockAllFlags::FUTURE | MlockAllFlags::ONFAULT))));
    out.push(format!("munlockall {}", shape(&os.munlockall())));
    out.push(format!(
        "mbind default {}",
        shape(&os.mbind(&m, 0..PAGE, MemPolicy::Default, &NodeMask::default(), MbindFlags::empty()))
    ));
    out.push(format!("mbind node 0 {}", shape(&os.mbind(&m, 0..PAGE, MemPolicy::Bind, &NodeMask::of([0]), MbindFlags::empty()))));
    out.push(format!("mbind node 900 {}", shape(&os.mbind(&m, 0..PAGE, MemPolicy::Bind, &NodeMask::of([900]), MbindFlags::empty()))));
    out.push(format!("set_mempolicy {}", shape(&os.set_mempolicy(MemPolicy::Local, Default::default(), &NodeMask::default()))));
    out.push(format!("get_mempolicy {:?}", os.get_mempolicy().map(|p| p.policy)));
    out.push(format!(
        "set_mempolicy default {}",
        shape(&os.set_mempolicy(MemPolicy::Default, Default::default(), &NodeMask::default()))
    ));
    // SAFETY: the run is writable; a touch makes page 0 resident, so it has a node.
    unsafe { m.as_ptr().write(1) };
    let mut status = [-1i32; 1];
    let r = os.move_pages(None, &[m.as_ptr().addr()], None, &mut status, MoveFlags::empty());
    out.push(format!("move_pages {} on a node {}", shape(&r), status[0] >= 0));
    out
}

/// Doors: `os.mlock`, `os.mlock2`, `os.munlock`, `os.mlockall`, `os.munlockall`, `os.mbind`, `os.set_mempolicy`, `os.get_mempolicy`, `os.move_pages`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and NUMA calls")]
fn locking_and_policy_answer_alike() {
    alike(&policy(&Host), &policy(&parts! {}));
    alike(&policy(&Host), &policy(&counted()));
}

/// The newer memory doors: a guard region, a sealed run, an advice on the process's own pages,
/// a collapse request, a secret memory file. Each is checked by what both worlds must agree on.
pub(crate) fn newer<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let mut out = vec![];
    let m = os.mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    out.push(format!("guard {}", shape(&os.madvise_guard_install(&m, 3 * PAGE..4 * PAGE))));
    let collapse = os.madvise_collapse(&m, 0..4 * PAGE);
    out.push(format!(
        "collapse ok or refused {}",
        collapse.is_ok() || matches!(collapse.as_ref().map_err(io::Error::raw_os_error), Err(Some(libc::EINVAL | libc::EAGAIN)))
    ));
    let pidfd = os.pidfd_open(os.getpid()).expect("pidfd_open");
    let r = os.process_madvise(&pidfd, &[(m.as_ptr().addr(), PAGE)], ProcessAdvice::Cold);
    out.push(format!("process_madvise {r:?}"));
    let sealed = os.mmap_anon(PAGE, Prot::READ, MapFlags::PRIVATE).expect("mmap_anon");
    out.push(format!("mseal {}", shape(&os.mseal(&sealed, 0..PAGE))));
    out.push(format!("mprotect sealed {}", shape(&os.mprotect(&sealed, 0..PAGE, Prot::READ_WRITE))));
    // A sealed run cannot be unmapped: kept for the process on purpose.
    sealed.leak();
    let secret = os.memfd_secret();
    out.push(format!(
        "secret ok or ENOSYS {}",
        secret.is_ok() || secret.as_ref().err().and_then(io::Error::raw_os_error) == Some(libc::ENOSYS)
    ));
    out
}

/// Runs only with its process to itself (see [`alone`]): a sibling test's `mlockall(MCL_FUTURE)`
/// locks every new mapping, and a guard region cannot be installed in a locked one (`EINVAL`).
///
/// Doors: `os.madvise_guard_install`, `os.madvise_collapse`, `os.process_madvise`, `os.mseal`, `os.memfd_secret`, `os.pidfd_open`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and process calls")]
fn the_newer_memory_doors_answer_alike() {
    if !alone() {
        return;
    }
    alike(&newer(&Host), &newer(&parts! {}));
    alike(&newer(&Host), &newer(&counted()));
}

/// The discarding advice on the caller's own pages: a written page reads zeroes after
/// `DontNeed`, a page with `Cold` keeps its bytes, and too many ranges are `EINVAL`.
fn discard<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let m = os.mmap_anon(2 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let p = m.as_ptr();
    // SAFETY: the run is 2 pages, readable and writable, and this test reaches it only through `p`.
    unsafe { p.write_bytes(0xAB, 2 * PAGE) };
    let pidfd = os.pidfd_open(os.getpid()).expect("pidfd_open");
    let cold = os.process_madvise(&pidfd, &[(p.addr() + PAGE, PAGE)], ProcessAdvice::Cold);
    // SAFETY: the first page of `m`, reached only through `p`; no Rust reference points into it.
    let dropped = unsafe { os.process_madvise_discard(&pidfd, &[(p.addr(), PAGE)], DiscardAdvice::DontNeed) };
    let too_many = vec![(p.addr(), PAGE); 1025];
    // SAFETY: every range is the first page of `m`, as above.
    let refused = unsafe { os.process_madvise_discard(&pidfd, &too_many, DiscardAdvice::DontNeed) };
    // SAFETY: the first page of `m` is mapped and readable; nothing else writes it now.
    let first = unsafe { p.read() };
    let q = p.wrapping_add(PAGE);
    // SAFETY: the second page of `m`, mapped and readable; nothing else writes it now.
    let second = unsafe { q.read() };
    vec![
        format!("cold {cold:?}"),
        format!("dontneed {dropped:?}"),
        format!("past IOV_MAX {}", shape(&refused)),
        format!("dropped page reads {first:#x}, cold page reads {second:#x}"),
    ]
}

/// Runs only with its process to itself (see [`alone`]): a sibling thread's mapping could merge with the sentinel's run and change what the advice covers.
///
/// Doors: `os.process_madvise`, `os.process_madvise_discard`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and process calls")]
fn discarding_advice_zeroes_the_callers_pages_alike() {
    if !alone() {
        return;
    }
    let system = discard(&Host);
    assert_eq!(system[3], "dropped page reads 0x0, cold page reads 0xab", "{system:?}");
    alike(&system, &discard(&parts! {}));
    alike(&system, &discard(&counted()));
}

/// The kernel's sentinel for the calling process (`PIDFD_SELF_PROCESS`, -10001), which a program
/// names as its own constant and the world passes to the kernel as given.
// SAFETY: the kernel reads -10001 as the calling process wherever a pidfd is taken; it is never
// a descriptor number, so nothing closes or reuses it, and it is not -1.
const PIDFD_SELF_PROCESS: BorrowedFd<'static> = unsafe { BorrowedFd::borrow_raw(-10001) };

/// Advice through the sentinel, as a block store releases a block: one `Cold` range and one
/// `DontNeedLocked` range, with no pidfd opened. A sentinel is a kernel number, not a resource a
/// part made, so the case runs on a world whose system calls take a borrowed descriptor.
fn self_sentinel<W: World>(w: &W) -> Vec<String>
where
    for<'a> BorrowedFd<'a>: AsDescriptor<W::Os>,
{
    let os = w.os();
    let m = os.mmap_anon(2 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let p = m.as_ptr();
    // SAFETY: the run is 2 pages, readable and writable, and this test reaches it only through `p`.
    unsafe { p.write_bytes(0xCD, 2 * PAGE) };
    let cold = os.process_madvise(&PIDFD_SELF_PROCESS, &[(p.addr() + PAGE, PAGE)], ProcessAdvice::Cold);
    // SAFETY: the first page of `m`, reached only through `p`; no Rust reference points into it.
    let dropped = unsafe { os.process_madvise_discard(&PIDFD_SELF_PROCESS, &[(p.addr(), PAGE)], DiscardAdvice::DontNeedLocked) };
    // SAFETY: the first page of `m` is mapped and readable; nothing else writes it now.
    let first = unsafe { p.read() };
    vec![format!("cold {cold:?}"), format!("dontneed locked {dropped:?}"), format!("dropped page reads {first:#x}")]
}

/// Runs only with its process to itself (see [`alone`]): a sibling thread's mapping could merge with the sentinel's run and change what the advice covers.
///
/// Doors: `os.process_madvise`, `os.process_madvise_discard`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and process calls")]
fn the_self_sentinel_reaches_the_kernel_alike() {
    if !alone() {
        return;
    }
    let system = self_sentinel(&Host);
    assert_eq!(system, ["cold Ok(4096)", "dontneed locked Ok(4096)", "dropped page reads 0x0"]);
    alike(&system, &self_sentinel(&parts! {}));
    alike(&system, &self_sentinel(&counted()));
}

/// A page scan of a run with its first and third pages written: the regions, their categories
/// and the walk's end, as the kernel reports them in both worlds (each scans its own pages).
pub(crate) fn scan<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let m = os.mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let third = m.as_ptr().wrapping_add(2 * PAGE);
    // SAFETY: page 0 of the 4-page run, readable and writable, reached only through `as_ptr`.
    unsafe { m.as_ptr().write(1) };
    // SAFETY: page 2 of the run, as page 0.
    unsafe { third.write(1) };
    let all = os.pagemap_scan(&m, 0..4 * PAGE, &Default::default()).expect("pagemap_scan");
    let mut out: Vec<String> = all.regions.iter().map(|r| format!("{:?} {:#x}", r.range, r.categories.bits())).collect();
    out.push(format!("walk end {:#x}", all.walk_end));
    out.push(format!("unaligned {}", shape(&os.pagemap_scan(&m, 1..PAGE, &Default::default()))));
    out.push(format!("past the run {}", shape(&os.pagemap_scan(&m, 0..5 * PAGE, &Default::default()))));
    out
}

/// Runs only with its process to itself (see [`alone`]): a sibling thread's mapping or THP could
/// merge with the run and change its regions between the worlds.
///
/// Doors: `os.pagemap_scan`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and page tables")]
fn a_page_scan_reports_alike() {
    if !alone() {
        return;
    }
    let system = scan(&Host);
    // `PAGE_IS_PRESENT` (bit 3) on the written pages, and the walk reached the range's end.
    assert!(system[0].starts_with("0..4096 ") && system.contains(&"walk end 0x4000".to_owned()), "{system:?}");
    alike(&system, &scan(&parts! {}));
    alike(&system, &scan(&counted()));
}

/// A page scan of addresses no world mapping owns (a driver's allocation, made here outside the
/// world under test): its first and third pages written, the regions as addresses.
pub(crate) fn scan_addresses<W: World>(w: &W) -> Vec<String> {
    let outside = Host.os().mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("the driver's allocation");
    let start = outside.as_ptr().addr();
    // SAFETY: page 0 of the 4-page run, readable and writable, reached only through `as_ptr`.
    unsafe { outside.as_ptr().write(1) };
    // SAFETY: page 2 of the run, as page 0.
    unsafe { outside.as_ptr().wrapping_add(2 * PAGE).write(1) };
    let os = w.os();
    let all = os.pagemap_scan_addresses(start..start + 4 * PAGE, &Default::default()).expect("pagemap_scan_addresses");
    let mut out: Vec<String> = all
        .regions
        .iter()
        .map(|r| format!("{:?} {:#x}", (r.range.start - start)..(r.range.end - start), r.categories.bits()))
        .collect();
    out.push(format!("walk end {:#x}", all.walk_end - start));
    out.push(format!("unaligned {}", shape(&os.pagemap_scan_addresses(start + 1..start + PAGE, &Default::default()))));
    out
}

/// Runs only with its process to itself (see [`alone`]), as [`a_page_scan_reports_alike`].
///
/// Doors: `os.pagemap_scan_addresses`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and page tables")]
fn a_page_scan_of_addresses_outside_the_world_reports_alike() {
    if !alone() {
        return;
    }
    let system = scan_addresses(&Host);
    assert!(
        system[0].starts_with("0..4096 ") && system.contains(&"walk end 0x4000".to_owned()) && system.contains(&"unaligned errno 22".to_owned()),
        "{system:?}"
    );
    alike(&system, &scan_addresses(&parts! {}));
    alike(&system, &scan_addresses(&counted()));
}

/// The address-hinted door: `MAP_FIXED_NOREPLACE` over a mapped address is `EEXIST`, over a free
/// one maps there.
fn at_address<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let hold = os.mmap_anon(2 * PAGE, Prot::NONE, MapFlags::PRIVATE).expect("mmap_anon");
    let at = hold.as_ptr().addr();
    let mut out = vec![format!("over a mapping {}", shape(&os.mmap_anon_at(at, PAGE, Prot::READ, MapFlags::PRIVATE)))];
    match os.munmap(hold, 0..2 * PAGE) {
        Ok(_) => {}
        Err(HandBackError { error: e, .. }) => out.push(format!("munmap {e}")),
    }
    let m = os.mmap_anon_at(at, PAGE, Prot::READ, MapFlags::PRIVATE);
    out.push(format!("at a freed address {} there {}", shape(&m), m.as_ref().is_ok_and(|m| m.as_ptr().addr() == at)));
    out
}

/// Runs only with its process to itself (see [`alone`]): a sibling thread's mapping could take the freed address between the two sides.
///
/// Doors: `os.mmap_anon_at`.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn a_hinted_mapping_answers_alike() {
    if !alone() {
        return;
    }
    alike(&at_address(&Host), &at_address(&parts! {}));
    alike(&at_address(&Host), &at_address(&counted()));
}

/// `MAP_FIXED` outside `mmap_fixed` is `EINVAL` and maps nothing; a huge-page mapping's length is
/// its run's, rounded up to whole huge pages, so its one `munmap` covers what the kernel mapped.
pub(crate) fn fixed_and_huge<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let fixed = MapFlags::from_bits_retain(MapFlags::PRIVATE.bits() | libc::MAP_FIXED);
    let mut out = vec![format!("anon MAP_FIXED {}", shape(&os.mmap_anon(PAGE, Prot::READ, fixed)))];
    let huge = os.mmap_anon(PAGE, Prot::READ | Prot::WRITE, MapFlags::PRIVATE | MapFlags::HUGETLB | MapFlags::NORESERVE);
    out.push(format!("huge {}", shape(&huge)));
    if let Ok(m) = huge {
        let len = m.len();
        out.push(format!("huge len rounded {}", len > PAGE && len.is_multiple_of(2 << 20)));
        out.push(format!("munmap whole {}", os.munmap(m, 0..len).is_ok()));
    }
    out
}

/// The huge page pool is the machine's: another process may take its last free page, so an
/// empty pool (`ENOMEM`, `EAGAIN`) is an answer, and two worlds that saw the pool differ (one
/// mapped, one found it empty) say so and stop.
///
/// Doors: `os.mmap_anon`, `os.munmap`.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn fixed_flags_and_huge_lengths_answer_alike() {
    let empty = |a: &[String]| a.get(1).is_some_and(|h| h == "huge errno 12" || h == "huge errno 11");
    let system = fixed_and_huge(&Host);
    assert_eq!(system[0], "anon MAP_FIXED errno 22", "{system:?}");
    if !empty(&system) {
        assert_eq!(system[1..3], ["huge ok", "huge len rounded true"], "{system:?}");
    }
    for other in [fixed_and_huge(&parts! {}), fixed_and_huge(&counted())] {
        if empty(&system) != empty(&other) {
            let _ = writeln!(io::stderr(), "skipped the rest: the huge page pool changed between the worlds ({system:?}, then {other:?})");
            return;
        }
        alike(&system, &other);
    }
}

/// A mapping's `smaps` entry: found by its address, its size, page size and flags as the kernel
/// writes them (a memory manager reads `KernelPageSize` and `VmFlags` there). The entry lies between
/// two pages with no access: the kernel merges neighbours of one protection into one entry.
fn smaps_entry<W: World>(w: &W) -> Vec<String> {
    let m = w.os().mmap_anon(6 * PAGE, Prot::NONE, MapFlags::PRIVATE).expect("mmap_anon");
    w.os().mprotect(&m, PAGE..5 * PAGE, Prot::READ_WRITE).expect("mprotect");
    let text = w.fs().read_to_string("/proc/self/smaps").expect("smaps");
    let head = format!("{:x}-", m.as_ptr().addr() + PAGE);
    let entry: Vec<&str> = text.lines().skip_while(|l| !l.starts_with(&head)).take_while(|l| !l.starts_with("VmFlags")).collect();
    let field = |k: &str| entry.iter().find(|l| l.starts_with(k)).map(|l| l.split_whitespace().skip(1).collect::<Vec<_>>().join(" "));
    let flags = text.lines().skip_while(|l| !l.starts_with(&head)).find(|l| l.starts_with("VmFlags")).unwrap_or_default();
    let maps = w.fs().read_to_string("/proc/self/maps").expect("maps");
    let line = maps.lines().find(|l| l.starts_with(&head)).map(|l| l.split_whitespace().nth(1).unwrap_or_default().to_owned());
    vec![
        format!("size {:?}, page {:?}", field("Size:"), field("KernelPageSize:")),
        format!("read and write {}", flags.contains(" rd ") && flags.contains(" wr ")),
        format!("maps {line:?}"),
    ]
}

/// Runs only with its process to itself (see [`alone`]): a sibling thread's mapping could merge with this one, changing its smaps entry between the two sides.
///
/// Doors: `os.mmap_anon`, `os.mprotect`, `fs.read_to_string`.
#[test]
#[cfg_attr(miri, ignore = "real mappings and /proc")]
fn a_mappings_smaps_entry_answers_alike() {
    if !alone() {
        return;
    }
    let system = smaps_entry(&Host);
    assert_eq!(system, ["size Some(\"16 kB\"), page Some(\"4 kB\")", "read and write true", "maps Some(\"rw-p\")"]);
    alike(&system, &smaps_entry(&parts! {}));
    alike(&system, &smaps_entry(&counted()));
}
