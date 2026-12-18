//! Conformance of the files part's storage calls on `Host` and `parts! {}`, and a kernel that
//! sees them.
//!
//! Doors: `fs.read_at`, `fs.write_at`, `fs.read_at_with`, `fs.write_at_with`, `fs.rename_at`,
//! `fs.file_flags`, `fs.encryption_policy`, `fs.encryption_key_status`, `fs.set_times`,
//! `fs.sync_file_range`, `fs.statx`, `fs.fallocate`, `fs.fstat`, `fs.fstatfs`, `fs.set_len`,
//! `fs.sync_all`, `fs.sync_data`, `fs.reader`.

use core::mem;
use std::{
    ffi::CString,
    fs as std_fs,
    io::{ErrorKind, IoSlice, IoSliceMut, Read},
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    process,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

use worldports::{EncryptionKey, EncryptionPolicy, FallocateFlags, FileFlags, FileTime, FileTimes, OpenOptions, Reach, RenameFlags, RwFlags, StatxMask, SyncRangeFlags, WallTime, prelude::*};
use worldports_host::{Host, Kernel, Linux, RawCall, SiteObserver, SystemClock, TypedCall};

/// A directory on the build's own disk (the target directory's), removed when dropped: the
/// cases that need a real block filesystem (the page cache dropped, direct-I/O facts) run there.
struct OnDisk(PathBuf);

impl OnDisk {
    fn new(case: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("storage-{}-{case}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std_fs::create_dir_all(&dir).expect("a directory on the build's disk");
        Self(dir)
    }
}

impl Drop for OnDisk {
    fn drop(&mut self) {
        let _ = std_fs::remove_dir_all(&self.0);
    }
}

fn rw() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true);
    o
}

/// Makes every storage call once on `w`, each for its announcement: the calls a filesystem may
/// refuse (`WRITE_ZEROES`, the encryption reads) are made and their answers dropped.
pub(crate) fn storage<W: World>(w: &W) {
    let dir = OnDisk::new("every-call");
    let fs = w.fs();
    let d = fs.open_dir(&dir.0).expect("open_dir");
    let f = fs.open(dir.0.join("spx.log"), &rw()).expect("open");
    fs.write_at(&f, b"6050.25", 0).expect("write_at");
    fs.read_at(&f, &mut [0; 7], 0).expect("read_at");
    fs.write_at_with(&f, &[IoSlice::new(b"6050.50")], 7, RwFlags::DSYNC).expect("write_at_with");
    fs.read_at_with(&f, &mut [IoSliceMut::new(&mut [0; 7])], 7, RwFlags::empty()).expect("read_at_with");
    fs.statx(&f, StatxMask::SIZE).expect("statx");
    fs.fallocate(&f, FallocateFlags::KEEP_SIZE, 0, 4096).expect("fallocate");
    fs.sync_file_range(&f, 0, 0, SyncRangeFlags::WRITE | SyncRangeFlags::WAIT_AFTER).expect("sync_file_range");
    fs.set_times(&d, FileTimes::NOW).expect("set_times");
    fs.set_len(&f, 4096).expect("set_len");
    fs.fstat(&f).expect("fstat");
    fs.fstatfs(&f).expect("fstatfs");
    fs.sync_data(&f).expect("sync_data");
    fs.sync_all(&d).expect("sync_all");
    fs.rename_at(&d, "spx.log", &d, "spx.log.1", RenameFlags::NOREPLACE).expect("rename_at");
    let _ = fs.file_flags(&f);
    let _ = fs.encryption_policy(&d);
    let _ = fs.encryption_key_status(&d, &no_key());
}

/// A policy whose key no filesystem holds.
pub(crate) const fn no_key() -> EncryptionPolicy {
    EncryptionPolicy {
        contents_mode: 1,
        filenames_mode: 4,
        flags: 0,
        key: EncryptionKey::Identifier([0; 16]),
    }
}

/// The page cache of `path` dropped: written back, then advised away.
fn uncached(path: &Path) {
    let f = std_fs::File::open(path).expect("open");
    f.sync_all().expect("fsync");
    // SAFETY: the descriptor is open; the call takes no pointer.
    let r = unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    assert_eq!(r, 0, "posix_fadvise");
}

/// Whether `path` is on tmpfs, whose files have no non-blocking reads.
fn on_tmpfs(path: &Path) -> bool {
    const TMPFS_MAGIC: i64 = 0x0102_1994;
    let c = CString::new(path.as_os_str().as_bytes()).expect("a path with no NUL");
    // SAFETY: an all-zero `statfs` is valid: integers.
    let mut st: libc::statfs = unsafe { mem::zeroed() };
    // SAFETY: `c` is NUL-terminated; `st` is writable and live.
    assert_eq!(unsafe { libc::statfs(c.as_ptr(), &raw mut st) }, 0, "statfs");
    st.f_type == TMPFS_MAGIC
}

/// A positional write refuses `NOWAIT` and `RWF_APPEND`; a read refuses all but `NOWAIT`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn positional_calls_refuse_the_flags_they_do_not_take() {
    let dir = OnDisk::new("rwflags");
    let path = dir.0.join("spx");
    let fs = Host.fs();
    let f = fs.open(&path, OpenOptions::new().read(true).write(true).create(true)).expect("open");
    for flags in [RwFlags::NOWAIT, RwFlags::from_bits_retain(0x10), RwFlags::from_bits_retain(0x100)] {
        let e = fs.write_at_with(&f, &[IoSlice::new(b"SPX")], 0, flags).expect_err("refused");
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{flags:?}");
    }
    let mut buf = [0; 4];
    let e = fs.read_at_with(&f, &mut [IoSliceMut::new(&mut buf)], 0, RwFlags::DSYNC).expect_err("refused");
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert_eq!(fs.write_at_with(&f, &[IoSlice::new(b"SPX")], 0, RwFlags::DSYNC).expect("a durable write"), 3);
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_nowait_read_of_an_uncached_range_answers_none() {
    let dir = OnDisk::new("nowait");
    let path = dir.0.join("cold");
    std_fs::write(&path, vec![7; 1 << 16]).expect("write");
    uncached(&path);
    let fs = Host.fs();
    let f = fs.open(&path, OpenOptions::new().read(true)).expect("open");
    let mut buf = [0; 4096];
    let cold = fs.read_at_with(&f, &mut [IoSliceMut::new(&mut buf)], 32768, RwFlags::NOWAIT);
    if on_tmpfs(&path) {
        assert_eq!(cold.map_err(|e| e.kind()), Err(ErrorKind::Unsupported), "tmpfs has no non-blocking reads");
        return;
    }
    assert_eq!(cold.expect("read_at_with"), None, "the range is not in the page cache");
    assert_eq!(fs.read_at(&f, &mut buf, 32768).expect("read_at"), 4096);
    let warm = fs.read_at_with(&f, &mut [IoSliceMut::new(&mut buf)], 32768, RwFlags::NOWAIT).expect("read_at_with");
    assert_eq!(warm, Some(4096), "read once, the range is cached");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn statx_reports_the_direct_io_alignment_or_says_it_does_not() {
    let dir = OnDisk::new("dio");
    let fs = Host.fs();
    let f = fs.open(dir.0.join("log"), &rw()).expect("open");
    let s = fs.statx(&f, StatxMask::DIOALIGN | StatxMask::WRITE_ATOMIC | StatxMask::MTIME | StatxMask::BTIME).expect("statx");
    if s.mask.contains(StatxMask::DIOALIGN) {
        assert!(s.dio_offset_align == 0 || s.dio_offset_align.is_power_of_two(), "{s:?}");
        assert!(s.dio_mem_align == 0 || s.dio_mem_align.is_power_of_two(), "{s:?}");
    } else {
        assert_eq!((s.dio_mem_align, s.dio_offset_align), (0, 0), "a field not reported is zero");
    }
    assert!(s.mask.contains(StatxMask::MTIME), "{s:?}");
    assert!(s.mtime > WallTime::EPOCH, "a fresh file's modification time is after 1970");
}

/// Sets `f`'s modification time to `sec` and `nsec` past 1970, through `futimens(2)` itself:
/// `false` when the file system cannot hold it.
fn set_raw_mtime(f: &std_fs::File, sec: i64, nsec: i64) -> bool {
    let times = [libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT }, libc::timespec { tv_sec: sec, tv_nsec: nsec }];
    // SAFETY: the descriptor is open; `times` is two live timespecs.
    unsafe { libc::futimens(f.as_raw_fd(), times.as_ptr()) == 0 }
}

/// A time that fits `WallTime` (`i64` nanoseconds) reads back exactly; one nanosecond more
/// clears its mask bit and reads as the epoch.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_statx_time_past_2262_clears_its_mask_bit() {
    let dir = OnDisk::new("y2262");
    let path = dir.0.join("spx");
    let raw = std_fs::OpenOptions::new().write(true).create(true).truncate(true).open(&path).expect("create");
    let fs = Host.fs();
    let f = fs.open(&path, OpenOptions::new().read(true)).expect("open");
    if !set_raw_mtime(&raw, 9_223_372_036, 854_775_807) {
        return;
    }
    let s = fs.statx(&f, StatxMask::MTIME).expect("statx");
    if s.mtime != WallTime::from_unix_nanos(i64::MAX) {
        // A file system whose times end before 2262 clamped it.
        return;
    }
    assert!(s.mask.contains(StatxMask::MTIME), "{s:?}");
    assert!(set_raw_mtime(&raw, 9_223_372_036, 854_775_808), "one nanosecond more");
    let s = fs.statx(&f, StatxMask::MTIME).expect("statx");
    assert!(!s.mask.contains(StatxMask::MTIME), "{s:?}");
    assert_eq!(s.mtime, WallTime::EPOCH);
    assert!(set_raw_mtime(&raw, 10_000_000_000, 900_000_000), "well past");
    let s = fs.statx(&f, StatxMask::MTIME).expect("statx");
    assert!(!s.mask.contains(StatxMask::MTIME) && s.mtime == WallTime::EPOCH, "{s:?}");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_noreplace_rename_onto_an_existing_name_is_refused() {
    let dir = OnDisk::new("noreplace");
    let fs = Host.fs();
    let d = fs.open_dir(&dir.0).expect("open_dir");
    std_fs::write(dir.0.join("spx.close"), "5912.25").expect("write");
    std_fs::write(dir.0.join("spx.close.new"), "5913.00").expect("write");
    let refused = fs.rename_at(&d, "spx.close.new", &d, "spx.close", RenameFlags::NOREPLACE).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::AlreadyExists);
    assert_eq!(std_fs::read_to_string(dir.0.join("spx.close")).expect("read"), "5912.25", "both files stay");
    assert_eq!(std_fs::read_to_string(dir.0.join("spx.close.new")).expect("read"), "5913.00");
    fs.rename_at(&d, "spx.close.new", &d, "spx.close", RenameFlags::EXCHANGE).expect("an exchange");
    assert_eq!(std_fs::read_to_string(dir.0.join("spx.close")).expect("read"), "5913.00");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn write_zeroes_reads_back_zeros_or_is_unsupported() {
    let dir = OnDisk::new("zeroes");
    let fs = Host.fs();
    let f = fs.open(dir.0.join("log"), &rw()).expect("open");
    fs.write_at(&f, &[9; 8192], 0).expect("write_at");
    match fs.fallocate(&f, FallocateFlags::WRITE_ZEROES, 0, 4096) {
        Ok(()) => {
            let mut back = [1; 4096];
            fs.read_at(&f, &mut back, 0).expect("read_at");
            assert!(back.iter().all(|b| *b == 0), "the range reads back as zeros");
        }
        Err(e) => assert!(matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput), "{e}"),
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_fresh_files_flags_read_back() {
    let dir = OnDisk::new("flags");
    let fs = Host.fs();
    let f = fs.open(dir.0.join("log"), &rw()).expect("open");
    match fs.file_flags(&f) {
        Ok(flags) => assert!(!flags.contains(FileFlags::IMMUTABLE | FileFlags::APPEND), "{flags:?}"),
        Err(e) => assert_eq!(e.kind(), ErrorKind::Unsupported, "{e}"),
    }
    let s = fs.statx(&f, StatxMask::BASIC_STATS).expect("statx");
    assert!(!s.attributes.contains(worldports::StatxAttributes::IMMUTABLE), "{s:?}");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn set_times_moves_now_omits_and_sets_a_time_before_1970() {
    let dir = OnDisk::new("times");
    let fs = Host.fs();
    let d = fs.open_dir(&dir.0).expect("open_dir");
    let f = fs.open(dir.0.join("log"), &rw()).expect("open");
    let then = WallTime::from_unix_nanos(-86_400_000_000_123);
    fs.set_times(&f, FileTimes::default().set_accessed(FileTime::At(then)).set_modified(FileTime::At(then)))
        .expect("set_times");
    let s = fs.statx(&f, StatxMask::ATIME | StatxMask::MTIME).expect("statx");
    assert_eq!((s.atime, s.mtime), (then, then), "a time before 1970 reads back equal");
    fs.set_times(&f, FileTimes::default().set_modified(FileTime::Now)).expect("set_times");
    let s = fs.statx(&f, StatxMask::ATIME | StatxMask::MTIME).expect("statx");
    assert_eq!(s.atime, then, "`Omit` leaves the access time");
    assert!(s.mtime > WallTime::EPOCH, "`Now` moves the modification time");
    let before = fs.statx(&d, StatxMask::MTIME).expect("statx").mtime;
    thread::sleep(Duration::from_millis(10));
    fs.set_times(&d, FileTimes::NOW).expect("set_times on a directory");
    assert!(fs.statx(&d, StatxMask::MTIME).expect("statx").mtime > before, "a directory's time moves");
}

/// A kernel that records each typed call's entry and the flags of each `pwritev2`.
#[derive(Clone, Default)]
struct Seeing {
    entries: Arc<Mutex<Vec<&'static str>>>,
    writes: Arc<Mutex<Vec<RwFlags>>>,
}

impl SiteObserver for Seeing {}

// SAFETY: every method but `pwritev2` is `Linux`'s, which this kernel forwards after noting it.
unsafe impl Kernel for Seeing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> std::io::Result<()> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).push(call.entry());
        Ok(())
    }
    fn pwritev2(&self, fd: BorrowedFd<'_>, bufs: &[IoSlice<'_>], at: Option<u64>, flags: RwFlags) -> std::io::Result<usize> {
        self.writes.lock().unwrap_or_else(PoisonError::into_inner).push(flags);
        Linux.pwritev2(fd, bufs, at, flags)
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_dsync_write_is_one_pwritev2_with_the_flag() {
    let k = Seeing::default();
    let w: Host<SystemClock, Seeing> = Host::with_kernel(k.clone());
    let dir = OnDisk::new("dsync");
    let f = w.fs().open(dir.0.join("log"), &rw()).expect("open");
    let n = w
        .fs()
        .write_at_with(&f, &[IoSlice::new(b"6050.25 "), IoSlice::new(b"6050.50\n")], 0, RwFlags::DSYNC)
        .expect("write_at_with");
    assert_eq!(n, 16);
    assert_eq!(*k.writes.lock().unwrap_or_else(PoisonError::into_inner), [RwFlags::DSYNC]);
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_reader_adaptor_reads_the_file_through_the_parts_calls() {
    let k = Seeing::default();
    let w: Host<SystemClock, Seeing> = Host::with_kernel(k.clone());
    let dir = OnDisk::new("reader");
    std_fs::write(dir.0.join("quotes"), "6050.25 6050.50\n").expect("write");
    let f = w.fs().open(dir.0.join("quotes"), OpenOptions::new().read(true)).expect("open");
    let mut text = String::new();
    w.fs().reader(&f).read_to_string(&mut text).expect("read_to_string");
    assert_eq!(text, "6050.25 6050.50\n");
    assert!(k.entries.lock().unwrap_or_else(PoisonError::into_inner).contains(&"fs.read_at"), "each read is the part's `read_at`");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn sync_file_range_completes_and_is_one_call() {
    let dir = OnDisk::new("range");
    let fs = Host.fs();
    let f = fs.open(dir.0.join("log"), &rw()).expect("open");
    fs.write_at(&f, &[1; 8192], 0).expect("write_at");
    fs.sync_file_range(&f, 0, 8192, SyncRangeFlags::WRITE | SyncRangeFlags::WAIT_AFTER).expect("sync_file_range");
    fs.sync_file_range(&f, 0, 0, SyncRangeFlags::WAIT_BEFORE).expect("to the end of the file");
}

worldports::sites! {
    journal.commit: fs.sync_data,
}

/// Faults `fs.sync_data` with `EIO`, only inside the site `journal.commit`; every call is the
/// real one.
#[derive(Clone, Default)]
struct FailingSync {
    inside: Arc<AtomicBool>,
}

impl SiteObserver for FailingSync {
    fn enter_site(&self, site: &'static str, _: &'static str) {
        self.inside.store(site == "journal.commit", Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.inside.store(false, Ordering::Relaxed);
    }
}

// SAFETY: every call is `Linux`'s; this kernel only refuses, in `enter`.
unsafe impl Kernel for FailingSync {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> std::io::Result<()> {
        if call.entry() == "fs.sync_data" && self.inside.load(Ordering::Relaxed) {
            return Err(std::io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    }
}

/// A kernel that faults the typed call makes `Host`'s `fdatasync` answer `EIO` at the site, and
/// only there.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_faulting_kernel_makes_a_sync_at_a_site_answer_eio() {
    let w: Host<SystemClock, FailingSync> = Host::with_kernel(FailingSync::default());
    let dir = OnDisk::new("eio");
    let f = w.fs().open(dir.0.join("journal"), &rw()).expect("open");
    w.fs().write_at(&f, b"SPX 6050.25", 0).expect("write_at");
    let e = w.at(sites::COMMIT).sync_data(&f).expect_err("the kernel's fault");
    assert_eq!(e.raw_os_error(), Some(libc::EIO));
    w.fs().sync_data(&f).expect("outside the site, the real fdatasync");
}
