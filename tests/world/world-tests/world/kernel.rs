//! `Host` over a kernel of a test's own: each typed call announced to it and closed, a refusal
//! with no effect, a fault declared on a site reaching it once, the kernel check reading its
//! `uname`, and a count the kernel overstates refused.
//!
//! Doors: `Kernel::enter`, `Kernel::leave`, `Kernel::leak`, `Kernel::hand_over`,
//! `Kernel::for_worker`, `SiteObserver`, `Host::checked_with`, `Parts::kernel`.

use core::ffi::c_int;
use std::{
    any::Any,
    collections::BTreeMap,
    ffi::CStr,
    fs, io,
    num::NonZeroUsize,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    panic::{self, Location},
    path::Path,
    process,
    ptr::NonNull,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

use worldports::{
    Cells, Clock, DiscardAdvice, GetrandomFlags, HandBackError, IntoOwnedFd, IoasMapFlags, IommuOption, Leak, MapFlags, Mapping, MemfdFlags, MlockAllFlags, Net, Os, PageSize, Point, ProcessAdvice,
    Processes, Prot, Random, Reach, Rlimit, RlimitResource, Shm, ShmRegion, Site, SocketKind, Threads, Uname, VfioDmaFlags, WallClockId, WorkerError, WorkerMain, WorkerRequest, WorkerStart, World,
    WorldExt, os_calls,
};
use worldports_host::{Host, Kernel, Leaked, LibcOs, LibcProcesses, Linux, ManualClock, PosixShm, RAW_CALLS, RawCall, RawCalls, SiteObserver, SystemClock, TypedCall, parts};

use crate::{
    every_part, fs_storage, net, net_facts, os_memory, os_poller, os_process, os_ring, os_ring_fixed, os_ring_ops, os_ring_polls, os_sharing, os_vfio, processes, random, raw_calls::catalogue,
    signals, threads, told,
};

const PAGE: usize = 4096;

/// What a [`Counting`] kernel saw: per catalogue entry, its `enter`s and `leave`s.
#[derive(Default)]
struct Tally {
    calls: BTreeMap<&'static str, (u32, u32)>,
    failed: BTreeMap<&'static str, u32>,
    leaks: Vec<&'static str>,
    handed: u32,
    released: Vec<&'static str>,
    sites: Vec<String>,
}

/// Counts each typed call's `enter` and `leave`, and renders each call's detail; every call is
/// the real one.
#[derive(Clone, Default)]
pub(crate) struct Counting(Arc<Mutex<Tally>>);

impl Counting {
    fn tally<T>(&self, f: impl FnOnce(&mut Tally) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl SiteObserver for Counting {
    fn enter_site(&self, site: &'static str, call: &'static str) {
        self.tally(|t| t.sites.push(format!("enter {site} {call}")));
    }
    fn leave_site(&self) {
        self.tally(|t| t.sites.push("leave".to_owned()));
    }
    fn reach_point(&self, point: &'static str, _: Option<&mut dyn Any>) {
        self.tally(|t| t.sites.push(format!("reach {point}")));
    }
}
// SAFETY: every call is the real one (`Linux`'s); this kernel only counts, records or refuses.
unsafe impl Kernel for Counting {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        let shown = format!("{call:?}");
        assert!(shown.starts_with(call.entry()), "{shown}: a call's description starts with its entry");
        self.tally(|t| t.calls.entry(call.entry()).or_default().0 += 1);
        Ok(())
    }
    fn leave(&self, call: &TypedCall<'_>, outcome: Result<(), &io::Error>) {
        self.tally(|t| {
            t.calls.entry(call.entry()).or_default().1 += 1;
            if outcome.is_err() {
                *t.failed.entry(call.entry()).or_default() += 1;
            }
        });
    }
    fn leak(&self, resource: Leaked<'_>) {
        let kind = match resource {
            Leaked::Mapping { .. } => "mapping",
            Leaked::Fd(_) => "fd",
            Leaked::Socket(_) => "socket",
            Leaked::Region { .. } => "region",
            Leaked::Unmappable { error, .. } if error.raw_os_error() == Some(libc::EPERM) => "unmappable, EPERM",
            _ => "other",
        };
        self.tally(|t| t.leaks.push(kind));
    }
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        self.tally(|t| t.released.push("munmap"));
        // SAFETY: the caller's contract, passed on.
        unsafe { Linux.munmap(addr, len) }
    }
    fn close(&self, fd: OwnedFd) -> io::Result<()> {
        self.tally(|t| t.released.push("close"));
        Linux.close(fd)
    }
    fn hand_over(&self, _: BorrowedFd<'_>) -> io::Result<()> {
        self.tally(|t| t.handed += 1);
        Ok(())
    }
}

/// The production world over a [`Counting`] kernel: every conformance case runs on it as well.
pub(crate) fn counted() -> Host<SystemClock, Counting> {
    Host::with_kernel(Counting::default())
}

/// Makes the calls no conformance case makes, each for its announcement: the device calls on a
/// descriptor that is no device, which the kernel refuses, and the whole-process lock undone.
fn the_rest<W: World>(w: &W)
where
    for<'a> BorrowedFd<'a>: worldports::AsDescriptor<W::Os>,
{
    let os = w.os();
    let not_a_device = os.memfd_create(c"not-a-device", MemfdFlags::CLOEXEC).expect("memfd_create");
    let m = os.mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // A memfd is no `/dev/iommu` and no DFL port: each ioctl below is refused (`ENOTTY`) before
    // it reaches any memory.
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.iommufd_option(&not_a_device, IommuOption::HugePages, 0, None) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.iommufd_iova_ranges(&not_a_device, 0) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.iommufd_map(&not_a_device, 0, &m, 0..PAGE, 0, IoasMapFlags::READABLE) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.iommufd_unmap(&not_a_device, 0, 0, PAGE as u64) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.dfl_port_dma_map(&not_a_device, &m, 0..PAGE) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.dfl_port_dma_unmap(&not_a_device, 0) };
    // SAFETY: refused by the kernel, as above: a memfd is no VFIO container or device either.
    let _ = unsafe { os.vfio_map_dma(&not_a_device, &m, 0..PAGE, 0, VfioDmaFlags::READ) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.vfio_unmap_dma(&not_a_device, 0, PAGE as u64) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.iommufd_map_file(&not_a_device, 0, &not_a_device, 0..PAGE as u64, 0, IoasMapFlags::READABLE) };
    // SAFETY: refused by the kernel, as above.
    let _ = unsafe { os.vfio_device_dma_buf(&not_a_device, 0, &[0..PAGE as u64, PAGE as u64..2 * PAGE as u64]) };
    if os.mlockall(MlockAllFlags::FUTURE).is_ok() {
        os.munlockall().expect("munlockall");
    }
    let one = os.mmap_anon(PAGE, Prot::READ, MapFlags::PRIVATE).expect("mmap_anon");
    os.munmap_adjacent(vec![one]).map_err(|e| e.error).expect("munmap_adjacent");
    let core = os.getrlimit(RlimitResource::Core).expect("getrlimit");
    let _ = os.setrlimit(RlimitResource::Core, Rlimit { soft: core.soft, hard: core.hard });
    let _ = w.random().fill(&mut [0; 8]);
    let _ = os.madvise_collapse(&m, 0..PAGE);
    let _ = os.madvise_guard_install(&m, 0..PAGE);
    let _ = os.mseal(&m, 0..PAGE);
    let _ = os.memfd_secret();
    let _ = os.adopt_fd(OwnedFd::from(fs::File::open("/dev/null").expect("/dev/null")));
    if let Ok(at) = os.mmap_anon_at(0x7e00_0000_0000, PAGE, Prot::READ_WRITE, MapFlags::PRIVATE) {
        drop(at);
    }
    let _ = os.clock_gettime(WallClockId::Realtime);
    let me = os.pidfd_open(os.getpid()).expect("pidfd_open");
    // SAFETY: `m` is this test's own page, which no reference points into; dropped, it reads as
    // zeros.
    let _ = unsafe { os.process_madvise_discard(&me, &[(m.as_ptr().addr(), PAGE)], DiscardAdvice::DontNeed) };
    static CALL: AtomicU32 = AtomicU32::new(0);
    let name = format!("worldports-kernel-{}-{}", process::id(), CALL.fetch_add(1, Ordering::Relaxed));
    let shm = w.shm();
    if let Ok(r) = shm.create(&name, PAGE, PageSize::Base) {
        drop(r);
        let _ = shm.open(&name);
    }
    let _ = shm.unlink(&name);
    let _ = Host.shm().unlink(&name); // where `w` refused it
    // A handle dropped unjoined: its thread runs on, and the handle's release is told.
    drop(w.threads().spawn("spx-idle", || ()).expect("spawn"));
}

/// Every typed call of `LibcOs` and `PosixShm` over a kernel announces itself with its catalogue
/// entry and closes once: the conformance cases and [`the_rest`] reach every entry, and each
/// `enter` has its `leave`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_typed_call_announces_itself_and_closes() {
    let k = Counting::default();
    let w: Host<SystemClock, Counting> = Host::with_kernel(k.clone());
    every_call(&w);
    let calls = k.tally(|t| t.calls.clone());
    for (entry, (enters, leaves)) in &calls {
        assert_eq!(enters, leaves, "{entry}: {enters} enter, {leaves} leave");
    }
    let missing: Vec<_> = catalogue()
        .into_iter()
        .filter(|e| !net_facts::NEEDS_A_CLOCK.contains(e) && !net_facts::NEEDS_A_CAPABILITY.contains(e) && *e != processes::ENDS_THE_PROCESS && !calls.contains_key(e))
        .collect();
    assert!(missing.is_empty(), "never announced: {missing:?}");
    // Besides the catalogue's: `ToldClock`'s calls, and the releases, told under their rows' names.
    let strays: Vec<_> = calls
        .keys()
        .filter(|e| !catalogue().contains(e) && !e.starts_with("clock.") && RawCalls::of_release(e).is_none())
        .collect();
    assert!(strays.is_empty(), "announced, and not in the catalogue: {strays:?}");
    for release in RAW_CALLS.iter().map(|row| row.entry).filter(|entry| entry.ends_with("::drop")) {
        assert!(calls.contains_key(release), "{release} was told to nobody");
    }
}

/// Makes every typed call of `Host`'s parts at least once: every conformance case, then
/// [`the_rest`].
pub(crate) fn every_call<K: Kernel + Default>(w: &Host<SystemClock, K>) {
    os_memory::mappings(w);
    os_memory::files(w);
    os_memory::policy(w);
    os_memory::newer(w);
    os_memory::scan(w);
    os_memory::scan_addresses(w);
    os_memory::fixed_and_huge(w);
    os_process::identity(w);
    os_process::descriptors(w);
    worldports::conformance::descriptor_given_up(w).expect("a number given up");
    worldports::conformance::descriptor_duplicated_high(w).expect("a duplicate made high");
    os_process::knobs(w);
    os_process::scheduling(w);
    os_process::helpers(w);
    os_process::own_stack(w);
    os_process::pidfs_reopen(w);
    os_process::readiness(w);
    os_process::eventfds(w);
    os_process::facts(w);
    random::fills(w);
    threads::spawns(w);
    fs_storage::storage(w);
    told::programs(w);
    every_part::every_part(w);
    processes::calls(w);
    signals::calls(w);
    static RUN: AtomicU32 = AtomicU32::new(0);
    let run = RUN.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kernel-{}-{run}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    net::sockets(w, &dir);
    net_facts::facts(w);
    net_facts::xdp(w);
    os_poller::poller(w);
    os_ring::ring(w);
    os_ring_ops::ops(w);
    os_ring_fixed::fixed(w);
    os_ring_polls::looks(w);
    os_vfio::refused(w);
    os_sharing::sharing(w);
    fs::remove_dir_all(&dir).expect("clean up");
    the_rest(w);
}

/// Refuses the typed call `entry` with `errno` while armed, and counts the raw calls it lets
/// through.
#[derive(Clone)]
struct Faulty {
    entry: &'static str,
    errno: i32,
    armed: Arc<AtomicBool>,
    raw: Arc<AtomicU32>,
}

impl Faulty {
    fn on(entry: &'static str) -> Self {
        Self {
            entry,
            errno: libc::ENOMEM,
            armed: Arc::new(AtomicBool::new(true)),
            raw: Arc::default(),
        }
    }
    fn counted<T>(&self, answer: T) -> T {
        self.raw.fetch_add(1, Ordering::Relaxed);
        answer
    }
    fn raw_calls(&self) -> u32 {
        self.raw.load(Ordering::Relaxed)
    }
}

impl SiteObserver for Faulty {}
// SAFETY: every call is the real one (`Linux`'s); this kernel only counts, records or refuses.
unsafe impl Kernel for Faulty {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        if call.entry() == self.entry && self.armed.load(Ordering::Relaxed) {
            return Err(io::Error::from_raw_os_error(self.errno));
        }
        Ok(())
    }
    unsafe fn mmap(&self, addr: Option<NonNull<u8>>, len: NonZeroUsize, prot: Prot, flags: MapFlags, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
        // SAFETY: the caller's contract, passed on.
        self.counted(unsafe { Linux.mmap(addr, len, prot, flags, fd, offset) })
    }
    unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
        // SAFETY: the caller's contract, passed on.
        self.counted(unsafe { Linux.munmap(addr, len) })
    }
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
        self.counted(Linux.memfd_create(name, flags))
    }
    fn shm_open(&self, name: &CStr, create: bool) -> io::Result<OwnedFd> {
        self.counted(Linux.shm_open(name, create))
    }
    fn socketpair(&self, kind: SocketKind) -> io::Result<(OwnedFd, OwnedFd)> {
        self.counted(Linux.socketpair(kind))
    }
    fn dup(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
        self.counted(Linux.dup(fd))
    }
}

/// A typed call the kernel refuses answers the kernel's errno, unchanged, and makes no raw call.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_refused_call_answers_the_kernels_errno_and_has_no_effect() {
    fn refused<T>(entry: &'static str, call: impl FnOnce(&Host<SystemClock, Faulty>) -> io::Result<T>) {
        let k = Faulty::on(entry);
        let w = Host::with_kernel(k.clone());
        let e = call(&w).err().unwrap_or_else(|| panic!("{entry} was refused"));
        assert_eq!(e.raw_os_error(), Some(libc::ENOMEM), "{entry}");
        assert_eq!(k.raw_calls(), 0, "{entry} reached the kernel");
    }
    refused("os.mmap_anon", |w| w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).map(drop));
    refused("os.memfd_create", |w| w.os().memfd_create(c"refused", MemfdFlags::CLOEXEC).map(drop));
    refused("net.unix_seqpacket_pair", |w| w.net().unix_seqpacket_pair().map(drop));
    refused("shm.create", |w| w.shm().create("worldports-refused", PAGE, PageSize::Base).map(drop));
    refused("shm.open", |w| w.shm().open("worldports-refused").map(drop));
    refused("os.poll_by", |w| w.os().poll_by(&mut [], w.clock().now()));
    let k = Faulty::on("os.dup");
    let w = Host::with_kernel(k.clone());
    k.armed.store(false, Ordering::Relaxed);
    let fd = w.os().memfd_create(c"dup", MemfdFlags::CLOEXEC).expect("memfd_create");
    k.armed.store(true, Ordering::Relaxed);
    let before = k.raw_calls();
    assert_eq!(w.os().dup(&fd).err().and_then(|e| e.raw_os_error()), Some(libc::ENOMEM));
    assert_eq!(k.raw_calls(), before, "the refused dup reached the kernel");
}

/// A refused `munmap` gives the mapping back still mapped, its bytes intact; a refused
/// `munmap_adjacent` gives every mapping back.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn a_refused_munmap_gives_the_mapping_back() {
    let k = Faulty::on("os.munmap");
    k.armed.store(false, Ordering::Relaxed);
    let w = Host::with_kernel(k.clone());
    let m = w.os().mmap_anon(2 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // SAFETY: the run is 2 pages, readable and writable, and only this test reaches it.
    unsafe { m.as_ptr().write_bytes(0x5a, 2 * PAGE) };
    k.armed.store(true, Ordering::Relaxed);
    let before = k.raw_calls();
    let HandBackError { error: e, value: back } = w.os().munmap(m, 0..PAGE).expect_err("refused");
    assert_eq!(e.raw_os_error(), Some(libc::ENOMEM));
    assert_eq!(k.raw_calls(), before, "the refused munmap reached the kernel");
    assert_eq!(back.len(), 2 * PAGE);
    let last = back.as_ptr().wrapping_add(2 * PAGE - 1);
    // SAFETY: the run was given back, still mapped: its last byte is readable.
    assert_eq!(unsafe { last.read() }, 0x5a);

    let k = Faulty::on("os.munmap_adjacent");
    k.armed.store(false, Ordering::Relaxed);
    let w = Host::with_kernel(k.clone());
    let m = w.os().mmap_anon(2 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    k.armed.store(true, Ordering::Relaxed);
    let HandBackError { error: e, value: back } = w.os().munmap_adjacent(vec![m]).expect_err("refused");
    assert_eq!(e.raw_os_error(), Some(libc::ENOMEM));
    assert_eq!(back.iter().map(Mapping::len).sum::<usize>(), 2 * PAGE);
}

/// A call that cannot fail on Linux, refused by the kernel, is the kernel's bug: it panics with
/// the call's entry.
#[test]
#[should_panic(expected = "`os.getpid` cannot fail, and the kernel refused it")]
fn a_refused_call_that_cannot_fail_panics_naming_it() {
    let w = Host::with_kernel(Faulty::on("os.getpid"));
    let _ = w.os().getpid();
}

/// Answers `getrandom` with one byte more than it was given room for.
#[derive(Clone, Default)]
struct Overcounting;
impl SiteObserver for Overcounting {}
// SAFETY: `getrandom`'s count is not trusted (the typed layer checks it); every other call is `Linux`'s.
unsafe impl Kernel for Overcounting {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn getrandom(&self, buf: &mut [u8], _: GetrandomFlags) -> io::Result<usize> {
        Ok(buf.len() + 1)
    }
}

/// A count beyond the buffer the typed call passed is the kernel's bug, never an errno: it
/// panics, naming the call.
#[test]
#[should_panic(expected = "getrandom")]
fn a_count_beyond_the_buffer_panics_naming_the_call() {
    let w = Host::with_kernel(Overcounting);
    let _ = w.random().fill(&mut [0; 4]);
}

/// Answers `uname` with the release it was made with.
#[derive(Clone)]
struct Release(&'static str);
impl SiteObserver for Release {}
// SAFETY: `uname` is not trusted by any unsafe code; every other call is `Linux`'s.
unsafe impl Kernel for Release {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn uname(&self) -> io::Result<Uname> {
        let mut u = Linux.uname()?;
        self.0.clone_into(&mut u.release);
        Ok(u)
    }
}

/// The kernel check of a world over a kernel reads that kernel's `uname`, at `checked_with` and at
/// `check_kernel`.
#[test]
#[cfg_attr(miri, ignore = "the table's other fields are the real uname")]
fn the_kernel_check_reads_the_kernels_uname() {
    let old = Host::checked_with(Release("6.8.0-31-generic")).expect_err("6.8 is older than 7.0");
    assert!(old.to_string().contains("6.8"), "{old}");
    let w = Host::checked_with(Release("7.0.0-48-generic")).expect("7.0 is the floor");
    assert!(w.check_kernel().is_ok());
    assert!(Host::with_kernel(Release("none")).check_kernel().is_err(), "a release with no version is refused");
}

/// Declares a fault on a site: the first typed call inside site `site` is refused, and only
/// that one; where each hook was called from is kept.
#[derive(Clone)]
struct SiteFault {
    site: &'static str,
    inside: Arc<AtomicBool>,
    fired: Arc<AtomicU32>,
    lines: Arc<Mutex<Vec<(&'static str, u32)>>>,
}

impl SiteObserver for SiteFault {
    #[track_caller]
    fn enter_site(&self, site: &'static str, _call: &'static str) {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).push(("enter_site", Location::caller().line()));
        self.inside.store(site == self.site, Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.inside.store(false, Ordering::Relaxed);
    }
}
// SAFETY: every call is the real one (`Linux`'s); this kernel only counts, records or refuses.
unsafe impl Kernel for SiteFault {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    #[track_caller]
    fn enter(&self, _: &TypedCall<'_>) -> io::Result<()> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).push(("enter", Location::caller().line()));
        if self.inside.swap(false, Ordering::Relaxed) && self.fired.fetch_add(1, Ordering::Relaxed) == 0 {
            return Err(io::Error::from_raw_os_error(libc::EAGAIN));
        }
        Ok(())
    }
}

/// A world composed with `parts!` whose system calls and `sites` are one kernel: a fault declared
/// on a site fires exactly once, at the labelled call, and the kernel is told the program's line.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn a_fault_on_a_site_reaches_a_kernel_backed_part_once() {
    let k = SiteFault {
        site: "quotes.release",
        inside: Arc::default(),
        fired: Arc::default(),
        lines: Arc::default(),
    };
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let w = parts! {
        clock: clock.clone(),
        os: LibcOs::with_kernel(clock, k.clone()),
        shm: PosixShm::with_kernel(k.clone()),
        kernel: k.clone(),
    };
    let release: Site<os_calls::Munmap> = Site::__new("quotes.release");
    let m = w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    k.lines.lock().unwrap_or_else(PoisonError::into_inner).clear();
    let line = line!() + 1;
    let HandBackError { error: e, value: back } = w.at(release).munmap(m, 0..PAGE).expect_err("the site's fault");
    assert_eq!(e.raw_os_error(), Some(libc::EAGAIN));
    assert_eq!(k.fired.load(Ordering::Relaxed), 1);
    assert_eq!(*k.lines.lock().unwrap_or_else(PoisonError::into_inner), [("enter_site", line), ("enter", line)]);
    w.at(release).munmap(back, 0..PAGE).expect("the fault fires once");
    assert_eq!(k.fired.load(Ordering::Relaxed), 2, "the site was entered twice");
}

/// A resource kept for good, or handed out as an `OwnedFd`, is told to its kernel.
#[test]
#[cfg_attr(miri, ignore = "real mappings and descriptors")]
fn a_kept_or_handed_out_resource_is_told_to_its_kernel() {
    let k = Counting::default();
    let w = Host::with_kernel(k.clone());
    w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon").leak();
    let fd = w.os().memfd_create(c"handed", MemfdFlags::CLOEXEC).expect("memfd_create");
    let owned = fd.into_owned_fd().expect("Counting hands every descriptor over");
    assert!(owned.as_fd().try_clone_to_owned().is_ok());
    w.os().memfd_create(c"kept", MemfdFlags::CLOEXEC).expect("memfd_create").leak();
    w.net().unix_seqpacket_pair().expect("unix_seqpacket_pair").0.leak();
    let name = format!("worldports-kept-{}", process::id());
    w.shm().create(&name, PAGE, PageSize::Base).expect("shm create").leak();
    let _ = w.shm().unlink(&name);
    assert_eq!(k.tally(|t| (t.leaks.clone(), t.handed)), (vec!["mapping", "fd", "socket", "region"], 1));
}

/// Dropping a sealed mapping, whose `munmap` the kernel refuses, tells its kernel the run stays
/// mapped, with the refusal.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn a_sealed_mappings_drop_is_told_to_its_kernel() {
    let k = Counting::default();
    let w = Host::with_kernel(k.clone());
    let m = w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    w.os().mseal(&m, 0..PAGE).expect("mseal");
    drop(m);
    assert_eq!(k.tally(|t| (t.leaks.clone(), t.released.clone())), (vec!["unmappable, EPERM"], vec!["munmap"]));
}

/// Exits at once.
struct Quits;
impl WorkerMain<LibcProcesses<SystemClock, Counting>> for Quits {
    type World = Host<SystemClock, Counting>;
    fn main(_: &Self::World, _: WorkerStart<LibcProcesses<SystemClock, Counting>>) {
        process::exit(0);
    }
}

/// A kernel a worker cannot rebuild from nothing starts no worker.
#[test]
#[cfg_attr(miri, ignore = "the fork server")]
fn a_kernel_with_state_starts_no_worker() {
    let w = counted();
    let soon = w.clock().now() + Duration::from_secs(5);
    assert!(matches!(w.processes().fork_worker_by::<Quits>(&WorkerRequest::new(&[]), soon), Err(WorkerError::Unavailable(_))));
}

/// Over `Linux` the world is the zero-sized `Host` it was.
#[test]
fn over_linux_the_world_is_zero_sized() {
    assert_eq!(size_of::<Host>(), 0);
    assert_eq!(size_of::<LibcOs>(), 0);
    assert_eq!(size_of::<Linux>(), 0);
    assert_eq!(size_of::<Host<SystemClock, Linux>>(), 0);
    let _: Host = Host::default();
    assert!(panic::catch_unwind(|| thread::spawn(|| ()).join()).is_ok());
}

/// A resource is released through its kernel when dropped: a mapping's `munmap`, a descriptor's
/// `close`, and both for a region.
#[test]
#[cfg_attr(miri, ignore = "real mappings and descriptors")]
fn a_dropped_resource_is_released_through_its_kernel() {
    let k = Counting::default();
    let w = Host::with_kernel(k.clone());
    drop(w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon"));
    drop(w.os().memfd_create(c"dropped", MemfdFlags::CLOEXEC).expect("memfd_create"));
    let name = format!("worldports-dropped-{}", process::id());
    let r = w.shm().create(&name, PAGE, PageSize::Base).expect("shm create");
    assert!(!r.as_ptr().is_null());
    drop(r);
    let _ = w.shm().unlink(&name);
    assert_eq!(k.tally(|t| t.released.clone()), ["munmap", "close", "munmap", "close"]);
}

/// The kernel is told how each call ended: an error as an error, a refusal that gives a
/// resource back as well.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn the_kernel_is_told_how_each_call_ended() {
    let k = Counting::default();
    let w = Host::with_kernel(k.clone());
    let m = w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    assert!(w.os().mprotect(&m, 0..2 * PAGE, Prot::READ).is_err());
    let HandBackError { value: m, .. } = w.os().munmap(m, 0..2 * PAGE).expect_err("past the run");
    let memfd = w.os().memfd_create(c"fixed", MemfdFlags::CLOEXEC).expect("memfd_create");
    let HandBackError { value: back, .. } = w.os().mmap_fixed(m, 0..2 * PAGE, &memfd, 0, Prot::READ, MapFlags::SHARED).expect_err("past the run");
    assert_eq!(back.len(), 1, "the reservation is given back");
    let failed = k.tally(|t| t.failed.clone());
    assert_eq!(failed.get("os.mprotect"), Some(&1));
    assert_eq!(failed.get("os.munmap"), Some(&1));
    assert_eq!(failed.get("os.mmap_fixed"), Some(&1));
    assert_eq!(failed.get("os.mmap_anon"), None);
}

/// `Host` over a kernel tells it the program's labelled sites and points.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn host_tells_its_kernel_the_programs_sites() {
    let k = Counting::default();
    let w = Host::with_kernel(k.clone());
    let pid: Site<os_calls::Getpid> = Site::__new("quotes.who");
    let published: Site<Point> = Site::__new("quotes.published");
    let _ = w.at(pid).getpid();
    w.at(published).reach();
    assert_eq!(k.tally(|t| t.sites.clone()), ["enter quotes.who os.getpid", "leave", "reach quotes.published"]);
}

/// Advice reaches the kernel: pages populated for writing are resident.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn populated_pages_are_resident() {
    let w = counted();
    let m = w.os().mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    w.os().madvise_populate(&m, 0..4 * PAGE, true).expect("populate");
    let mut resident = [0u8; 4];
    w.os().mincore(&m, 0..4 * PAGE, &mut resident).expect("mincore");
    assert_eq!(resident.map(|b| b & 1), [1; 4]);
}

/// The host's values describe themselves.
#[test]
fn the_values_describe_themselves() {
    assert_eq!(format!("{:?}", PosixShm), "PosixShm");
    assert!(format!("{:?}", Cells::new()).starts_with("Cells(world "));
    assert_eq!(format!("{:?}", Cells::PROCESS), "Cells::PROCESS");
    let detail = |f: &mut std::fmt::Formatter<'_>| f.write_str("0..4096");
    let call = TypedCall::system::<os_calls::Munmap>(&detail);
    assert_eq!((call.to_string(), format!("{call:?}")), ("0..4096".to_owned(), "os.munmap 0..4096".to_owned()));
}

/// Records the flags of each `mmap` and `memfd_create`, refuses `MAP_FIXED` maps and
/// `memfd_create`, and answers `process_madvise` with nothing done.
#[derive(Clone, Default)]
struct Recording {
    maps: Arc<Mutex<Vec<c_int>>>,
    memfds: Arc<Mutex<Vec<u32>>>,
}
impl SiteObserver for Recording {}
// SAFETY: every call is the real one (`Linux`'s); this kernel only counts, records or refuses.
unsafe impl Kernel for Recording {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    unsafe fn mmap(&self, addr: Option<NonNull<u8>>, len: NonZeroUsize, prot: Prot, flags: MapFlags, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
        self.maps.lock().unwrap_or_else(PoisonError::into_inner).push(flags.bits());
        if flags.bits() & libc::MAP_FIXED != 0 {
            return Err(io::Error::from_raw_os_error(libc::ENOMEM));
        }
        // SAFETY: the caller's contract, passed on.
        unsafe { Linux.mmap(addr, len, prot, flags, fd, offset) }
    }
    fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
        self.memfds.lock().unwrap_or_else(PoisonError::into_inner).push(flags.bits());
        if flags.bits() & libc::MFD_HUGETLB != 0 {
            return Err(io::Error::from_raw_os_error(libc::ENOMEM));
        }
        Linux.memfd_create(name, flags)
    }
    unsafe fn process_madvise(&self, _: BorrowedFd<'_>, _: &[(usize, usize)], _: c_int) -> io::Result<usize> {
        Ok(0)
    }
}

/// The typed calls ask the kernel for the flags their kind of mapping needs.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn each_mapping_asks_for_its_flags() {
    let k = Recording::default();
    let w = Host::with_kernel(k.clone());
    let _anon = w.os().mmap_anon(PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let _at = w.os().mmap_anon_at(1 << 40, PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon_at");
    let maps = k.maps.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(maps, [libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE]);
    for (pages, size) in [(PageSize::Huge2M, libc::MFD_HUGE_2MB), (PageSize::Huge1G, libc::MFD_HUGE_1GB)] {
        assert!(w.shm().create("worldports-huge-flags", 1 << 30, pages).is_err());
        let last = k.memfds.lock().unwrap_or_else(PoisonError::into_inner).last().copied();
        assert_eq!(last, Some(libc::MFD_CLOEXEC | libc::MFD_HUGETLB | size), "{pages:?}");
    }
}

/// A `MAP_FIXED` the kernel refuses gives back the reservation's head and tail, each its own
/// mapping; refused before the kernel, the whole reservation comes back.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn a_refused_fixed_map_gives_back_what_survives() {
    let k = Recording::default();
    let w = Host::with_kernel(k.clone());
    let memfd = w.os().memfd_create(c"fixed", MemfdFlags::CLOEXEC).expect("memfd_create");
    let r = w.os().mmap_anon(4 * PAGE, Prot::NONE, MapFlags::PRIVATE).expect("reserve");
    let base = r.as_ptr().addr();
    let HandBackError { error: e, value: back } = w.os().mmap_fixed(r, PAGE..2 * PAGE, &memfd, 0, Prot::READ, MapFlags::SHARED).expect_err("refused");
    assert_eq!(e.raw_os_error(), Some(libc::ENOMEM));
    let runs: Vec<_> = back.iter().map(|m| (m.as_ptr().addr() - base, m.len())).collect();
    assert_eq!(runs, [(0, PAGE), (2 * PAGE, 2 * PAGE)]);
    let last = k.maps.lock().unwrap_or_else(PoisonError::into_inner).last().copied().unwrap_or(0);
    assert_eq!(last, libc::MAP_SHARED | libc::MAP_FIXED);

    let w = Host::with_kernel(Faulty::on("os.mmap_fixed"));
    let r = w.os().mmap_anon(2 * PAGE, Prot::NONE, MapFlags::PRIVATE).expect("reserve");
    let HandBackError { value: back, .. } = w.os().mmap_fixed(r, 0..PAGE, &memfd, 0, Prot::READ, MapFlags::SHARED).expect_err("refused");
    assert_eq!(back.iter().map(Mapping::len).collect::<Vec<_>>(), [2 * PAGE]);
}

/// Unmapping the middle keeps a head and tail of the right lengths, and two mappings with a gap
/// between them are not adjacent.
#[test]
#[cfg_attr(miri, ignore = "real mappings")]
fn unmapping_the_middle_leaves_two_mappings_that_are_not_adjacent() {
    let w = counted();
    let m = w.os().mmap_anon(4 * PAGE, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let parts = w.os().munmap(m, PAGE..2 * PAGE).expect("munmap the middle");
    let (head, tail) = (parts.head.expect("a head"), parts.tail.expect("a tail"));
    assert_eq!((head.len(), tail.len()), (PAGE, 2 * PAGE));
    let HandBackError { error: e, value: back } = w.os().munmap_adjacent(vec![head, tail]).expect_err("a gap between them");
    assert_eq!((e.raw_os_error(), back.len()), (Some(libc::EINVAL), 2));
}

/// `process_madvise` takes at most `IOV_MAX` ranges, refusing more before the kernel.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn process_madvise_takes_at_most_iov_max_ranges() {
    let w = Host::with_kernel(Recording::default());
    let me = w.os().pidfd_open(w.os().getpid()).expect("pidfd_open");
    let ranges = vec![(0_usize, 0_usize); 1025];
    assert_eq!(w.os().process_madvise(&me, &ranges[..1024], ProcessAdvice::Cold).expect("1024 ranges"), 0);
    let e = w.os().process_madvise(&me, &ranges, ProcessAdvice::Cold).expect_err("1025 ranges");
    assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
}
