//! Sites: a library names one of its world calls so a test can fault it or count it.
//!
//! `w.at(sites::SAVE).sync_all(&file)` is the call `w.fs().sync_all(&file)`, labelled. A
//! [`Site<C>`] is typed by its call `C`, so a site declared for `sync_all` labels only a
//! `sync_all`: the view [`At`] has that one method, and it knows which part to call. A world that
//! ignores labels compiles the view to the call itself; a test world journals each labelled call
//! (`quotes.save fs.sync_all`) and fires a fault declared on the site, through its
//! [`World::enter_site`] and the hooks beside it.

use core::{
    any::Any,
    cmp::Ordering,
    ffi::{CStr, c_int, c_void},
    fmt,
    marker::PhantomData,
    num::{NonZeroU64, NonZeroUsize},
    ops::Range,
    sync::atomic::{AtomicU32, AtomicU64},
};
use std::{
    ffi::{CString, OsString},
    io::{self, IoSlice, IoSliceMut},
    path::{Path, PathBuf},
    ptr::NonNull,
    string::String,
    thread,
    vec::Vec,
};

use super::CpuFeatures;
use super::{
    Advice, AsDescriptor, CapSet, CloneVm, Cns, CpuSet, DirEntry, DiscardAdvice, EncryptionPolicy, Env, Event, EventfdFlags, ExitStatus, FallocateFlags, FileFlags, FileHandle, FileTimes, FixedFile,
    FlockOp, Fs, Group, HandBackError, IdentifyPage, Interest, IoasMapFlags, IommuOption, IovaRanges, KeyStatus, Library, LoadFailure, LoadFlags, LoadedObject, Loader, MapFlags, MbindFlags,
    MemPolicy, MemPolicyFlags, MemfdFlags, Metadata, MlockAllFlags, MoveFlags, MsyncFlags, NodeMask, NvmeNamespace, OfdLock, OpenOptions, Os, PageScan, PageScanReport, PageSize, Pgid, Pid, PollEntry,
    ProcessAdvice, Prot, Pthread, Random, RandomStream, RenameFlags, RingConfig, RingOp, RingStats, Rlimit, RlimitResource, RwFlags, SchedPolicy, Seals, Shm, Signal, Slot, StatFlags, StatFs,
    StatusFlag, StatusFlags, Statx, StatxMask, SyncRangeFlags, ThreadMemPolicy, ThreadStack, Threads, Tid, Token, Uname, UnlinkFlags, Unmapped, WaitEnd, Watched, World, XattrFlags,
};
use crate::{Timestamp, WallClockId, WallTime};

/// One call, as a type: what a [`Site`] is declared for. The contract writes one for each call of
/// its parts (`fs_calls::SyncAll` is `fs.sync_all`).
///
/// Its one const is the whole contract: any item added to it has a default. Only the contract's
/// own calls have labelled methods (`At`'s).
///
/// `Call` is open: a library implements it for calls of its own, such as each entry of a C library
/// it binds, so a test world can count and fault them by entry. Such an `ENTRY` is
/// `<library>.<entry>`. The prefixes `clock`, `fs`, `env`, `os`, `net`, `shm`, `loader`,
/// `random`, `threads`, `processes`, `signals` and `trap` are the contract's. [`World::at`] labels
/// only the contract's own calls: a `Site` of another library's call has no method.
///
/// ```
/// use worldports::Call;
///
/// /// `ibv_post_send`, one entry of the verbs library a device layer binds.
/// struct PostSend;
///
/// impl Call for PostSend {
///     const ENTRY: &'static str = "verbs.ibv_post_send";
/// }
///
/// assert_eq!(PostSend::ENTRY, "verbs.ibv_post_send");
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a call a site can label",
    label = "a site is declared for a part's call",
    note = "declare sites with `sites! {{ <library>.<site>: <part>.<call> }}` (`quotes.save: fs.sync_all`)"
)]
pub trait Call {
    /// The call's catalogue entry (`fs.sync_all`).
    const ENTRY: &'static str;
}

/// A library's table of sites, as `sites!` writes it (`sites::TABLE`): each site's name and the
/// catalogue entry of the call it labels.
///
/// A test world reads a library's table to check that a fault it is given names a real site.
#[derive(Clone, Copy, Debug)]
pub struct Sites {
    rows: &'static [(&'static str, &'static str)],
}

impl Sites {
    /// Returns the table of these rows; `sites!` writes it.
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(rows: &'static [(&'static str, &'static str)]) -> Self {
        Self { rows }
    }
    /// Returns each site's name and its call's catalogue entry (`("quotes.save",
    /// "fs.sync_all")`).
    #[must_use]
    pub const fn rows(&self) -> &'static [(&'static str, &'static str)] {
        self.rows
    }
}

/// A named site of a library: a call `C` the library labels so a test can fault it or count it.
pub struct Site<C: Call> {
    name: &'static str,
    call: PhantomData<fn() -> C>,
}

impl<C: Call> Site<C> {
    /// Returns the site named `name` (`quotes.save`); `sites!` writes it.
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(name: &'static str) -> Self {
        Self { name, call: PhantomData }
    }
    /// Returns the site's name, `<library>.<site>`.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }
}
impl<C: Call> Clone for Site<C> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<C: Call> Copy for Site<C> {}
impl<C: Call> fmt::Debug for Site<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, C::ENTRY)
    }
}

/// A world seen through one site: it has the one method the site was declared for, which calls
/// the part that method belongs to. Made by [`World::at`].
#[must_use = "a labelled view makes no call until its method is called"]
pub struct At<'w, W, C: Call> {
    world: &'w W,
    site: Site<C>,
}

impl<'w, W: World, C: Call> At<'w, W, C> {
    #[inline]
    pub(crate) const fn new(world: &'w W, site: Site<C>) -> Self {
        Self { world, site }
    }
    /// Marks the call the view is about to make, until the guard drops. It passes the program's
    /// line on to `enter_site`, so a fault a test world fires there names it.
    #[inline]
    #[track_caller]
    fn enter(&self) -> Leave<'w, W> {
        self.world.enter_site(self.site.name, C::ENTRY);
        Leave(self.world)
    }
}

/// A place in a library's code where it calls nothing: a site declared as `point` (a bare point,
/// `Site<Point>`) or `point(T)` (a payload point, `Site<Point<T>>`) in `sites!`.
///
/// A test world may park or kill a process there; at a payload point a test's hook may change
/// the payload. A point never fails: it is no call. Reached through [`World::at`]:
/// `w.at(sites::AFTER_PUBLISH).reach()`.
pub struct Point<T: 'static = ()>(PhantomData<fn(&mut T)>);

impl<T: 'static> Call for Point<T> {
    const ENTRY: &'static str = "point";
}

impl<W: World> At<'_, W, Point> {
    /// Reaches the bare point: [`World::reach_point`] with no payload. A world that
    /// ignores labels does nothing; a test world counts the arrival.
    #[inline(always)]
    #[track_caller]
    pub fn reach(self) {
        self.world.reach_point(self.site.name, None);
    }
}

impl<W: World, T: 'static> At<'_, W, Point<T>> {
    /// Reaches the payload point with `payload`: [`World::reach_point`] with it. A world
    /// that ignores labels leaves it as it was; a test's hook may change it.
    #[inline(always)]
    #[track_caller]
    pub fn reach_with(self, payload: &mut T) {
        self.world.reach_point(self.site.name, Some(payload as &mut dyn Any));
    }
}

/// Ends a labelled call.
struct Leave<'w, W: World>(&'w W);
impl<W: World> Drop for Leave<'_, W> {
    #[inline]
    fn drop(&mut self) {
        self.0.leave_site();
    }
}

/// The call markers and each view's one method, from one list per part. A part's `unsafe fn`s
/// get an `unsafe` view, which passes its caller's obligation on to the part's method unchanged.
macro_rules! calls {
    ($Part:ident = $Assoc:ident . $accessor:ident, $module:ident: $( $( #[$attr:meta] )* $Marker:ident = $entry:literal => fn $m:ident $( [ $( $g:tt )* ] )? $( ::<$tf:ident> )? ( $( $a:ident : $t:ty ),* ) -> $ret:ty ; )*
        $( ; unsafe: $( $UMarker:ident = $uentry:literal => fn $um:ident ( $( $ua:ident : $ut:ty ),* ) -> $uret:ty ; )* )?
    ) => {
        #[doc(hidden)]
        pub mod $module {
            $(
                #[doc = concat!("The call `", $entry, "`.")]
                $( #[$attr] )*
                pub struct $Marker;
                $( #[$attr] )*
                impl super::Call for $Marker {
                    const ENTRY: &'static str = $entry;
                }
            )*
            $($(
                #[doc = concat!("The call `", $uentry, "`, an `unsafe fn`.")]
                pub struct $UMarker;
                impl super::Call for $UMarker {
                    const ENTRY: &'static str = $uentry;
                }
            )*)?
            /// Every entry of this part, for the check against the macro's list.
            #[cfg(test)]
            pub(crate) const ENTRIES: &[&str] = &[$( $( #[$attr] )* $entry, )* $($( $uentry, )*)?];
        }
        $(
            $( #[$attr] )*
            impl<W: World<$Assoc = P>, P: $Part> At<'_, W, $module::$Marker> {
                #[doc = concat!("Makes the labelled call `", $entry, "`.")]
                ///
                /// # Errors
                /// As the part's own method.
                #[inline]
                #[track_caller]
                pub fn $m $( < $( $g )* > )? (self, $( $a: $t ),*) -> $ret {
                    let _leave = self.enter();
                    self.world.$accessor().$m $( ::<$tf> )? ($( $a ),*)
                }
            }
        )*
        $($(
            impl<W: World<$Assoc = P>, P: $Part> At<'_, W, $module::$UMarker> {
                #[doc = concat!("Makes the labelled call `", $uentry, "`.")]
                ///
                /// # Errors
                /// As the part's own method.
                ///
                /// # Safety
                #[doc = concat!("As [`", stringify!($Part), "::", stringify!($um), "`]'s: the view adds no obligation and removes none.")]
                #[inline]
                #[track_caller]
                #[expect(unsafe_code, reason = "a labelled `unsafe` call: the caller upholds the part's `# Safety`, which this view forwards")]
                pub unsafe fn $um(self, $( $ua: $ut ),*) -> $uret {
                    let _leave = self.enter();
                    // SAFETY: this method's `# Safety` is the part method's, which the caller
                    // upholds; the view passes the same arguments and touches nothing else.
                    unsafe { self.world.$accessor().$um($( $ua ),*) }
                }
            }
        )*)?
    };
}

calls! { Fs = Fs.fs, fs:
    Open = "fs.open" => fn open(path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<P::File>;
    Read = "fs.read" => fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>>;
    ReadToString = "fs.read_to_string" => fn read_to_string(path: impl AsRef<Path>) -> io::Result<String>;
    Write = "fs.write" => fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()>;
    ReadDir = "fs.read_dir" => fn read_dir(path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>>;
    Metadata = "fs.metadata" => fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata>;
    Statfs = "fs.statfs" => fn statfs(path: impl AsRef<Path>) -> io::Result<StatFs>;
    SyncAll = "fs.sync_all" => fn sync_all(file: &impl AsDescriptor<P>) -> io::Result<()>;
    SyncData = "fs.sync_data" => fn sync_data(file: &impl AsDescriptor<P>) -> io::Result<()>;
    CreateDirAll = "fs.create_dir_all" => fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()>;
    RemoveFile = "fs.remove_file" => fn remove_file(path: impl AsRef<Path>) -> io::Result<()>;
    Rename = "fs.rename" => fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()>;
    ReadLink = "fs.read_link" => fn read_link(path: impl AsRef<Path>) -> io::Result<PathBuf>;
    SymlinkMetadata = "fs.symlink_metadata" => fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata>;
    HardLink = "fs.hard_link" => fn hard_link(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()>;
    RemoveDir = "fs.remove_dir" => fn remove_dir(path: impl AsRef<Path>) -> io::Result<()>;
    OpenDir = "fs.open_dir" => fn open_dir(path: impl AsRef<Path>) -> io::Result<P::Dir>;
    OpenAt = "fs.open_at" => fn open_at(dir: &P::Dir, name: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<P::File>;
    LinkAt = "fs.link_at" => fn link_at(from: &impl AsDescriptor<P>, dir: &P::Dir, name: impl AsRef<Path>) -> io::Result<()>;
    UnlinkAt = "fs.unlink_at" => fn unlink_at(dir: &P::Dir, name: impl AsRef<Path>, flags: UnlinkFlags) -> io::Result<()>;
    StatAt = "fs.stat_at" => fn stat_at(dir: &P::Dir, name: impl AsRef<Path>, flags: StatFlags) -> io::Result<Metadata>;
    ReadAt = "fs.read_at" => fn read_at(file: &P::File, buf: &mut [u8], at: u64) -> io::Result<usize>;
    WriteAt = "fs.write_at" => fn write_at(file: &P::File, buf: &[u8], at: u64) -> io::Result<usize>;
    ReadAtWith = "fs.read_at_with" => fn read_at_with(file: &P::File, bufs: &mut [IoSliceMut<'_>], at: u64, flags: RwFlags) -> io::Result<Option<usize>>;
    WriteAtWith = "fs.write_at_with" => fn write_at_with(file: &P::File, bufs: &[IoSlice<'_>], at: u64, flags: RwFlags) -> io::Result<usize>;
    RenameAt = "fs.rename_at" => fn rename_at(from_dir: &P::Dir, from: impl AsRef<Path>, to_dir: &P::Dir, to: impl AsRef<Path>, flags: RenameFlags) -> io::Result<()>;
    FileFlags = "fs.file_flags" => fn file_flags(fd: &impl AsDescriptor<P>) -> io::Result<FileFlags>;
    EncryptionPolicy = "fs.encryption_policy" => fn encryption_policy(fd: &impl AsDescriptor<P>) -> io::Result<Option<EncryptionPolicy>>;
    EncryptionKeyStatus = "fs.encryption_key_status" => fn encryption_key_status(fd: &impl AsDescriptor<P>, policy: &EncryptionPolicy) -> io::Result<KeyStatus>;
    SetTimes = "fs.set_times" => fn set_times(fd: &impl AsDescriptor<P>, times: FileTimes) -> io::Result<()>;
    SyncFileRange = "fs.sync_file_range" => fn sync_file_range(fd: &impl AsDescriptor<P>, offset: u64, len: u64, flags: SyncRangeFlags) -> io::Result<()>;
    Fstat = "fs.fstat" => fn fstat(fd: &impl AsDescriptor<P>) -> io::Result<Metadata>;
    Fstatfs = "fs.fstatfs" => fn fstatfs(fd: &impl AsDescriptor<P>) -> io::Result<StatFs>;
    Statx = "fs.statx" => fn statx(fd: &impl AsDescriptor<P>, mask: StatxMask) -> io::Result<Statx>;
    SetLen = "fs.set_len" => fn set_len(fd: &impl AsDescriptor<P>, len: u64) -> io::Result<()>;
    Fallocate = "fs.fallocate" => fn fallocate(fd: &impl AsDescriptor<P>, mode: FallocateFlags, at: u64, len: u64) -> io::Result<()>;
    XattrGet = "fs.xattr_get" => fn xattr_get(fd: &impl AsDescriptor<P>, name: &CStr, buf: &mut [u8]) -> io::Result<usize>;
    XattrSet = "fs.xattr_set" => fn xattr_set(fd: &impl AsDescriptor<P>, name: &CStr, value: &[u8], flags: XattrFlags) -> io::Result<()>;
    Flock = "fs.flock" => fn flock(fd: &impl AsDescriptor<P>, op: FlockOp) -> io::Result<()>;
    OfdLock = "fs.ofd_lock" => fn ofd_lock(fd: &impl AsDescriptor<P>, lock: &OfdLock) -> io::Result<()>;
    OfdQuery = "fs.ofd_query" => fn ofd_query(fd: &impl AsDescriptor<P>, lock: &OfdLock) -> io::Result<OfdLock>;
    OpenByHandleAt = "fs.open_by_handle_at" => fn open_by_handle_at(mount: &impl AsDescriptor<P>, handle: &FileHandle, opts: &OpenOptions) -> io::Result<P::File>;
}

calls! { Random = Random.random, random:
    Fill = "random.fill" => fn fill(buf: &mut [u8]) -> io::Result<()>;
    NextU64 = "random.next_u64" => fn next_u64() -> io::Result<u64>;
    Stream = "random.stream" => fn stream(key: u64) -> io::Result<RandomStream>;
}

calls! { Threads = Threads.threads, threads:
    Spawn = "threads.spawn" => fn spawn[F: FnOnce() -> R + Send + 'static, R: Send + 'static](name: &str, f: F) -> io::Result<P::JoinHandle<R>>;
    Join = "threads.join" => fn join[R: Send + 'static](h: &mut P::JoinHandle<R>) -> io::Result<Option<thread::Result<R>>>;
    JoinBy = "threads.join_by" => fn join_by[R: Send + 'static](h: &mut P::JoinHandle<R>, deadline: Timestamp) -> io::Result<Option<thread::Result<R>>>;
    ParkBy = "threads.park_by" => fn park_by(deadline: Timestamp) -> Option<()>;
    Unpark = "threads.unpark" => fn unpark(t: &P::Thread) -> ();
    YieldNow = "threads.yield_now" => fn yield_now() -> ();
    Lock = "threads.lock" => fn lock['a, T: Send + 'a](m: &'a P::Mutex<T>) -> Option<P::MutexGuard<'a, T>>;
    LockBy = "threads.lock_by" => fn lock_by['a, T: Send + 'a](m: &'a P::Mutex<T>, deadline: Timestamp) -> Option<P::MutexGuard<'a, T>>;
    CondvarWaitBy = "threads.condvar_wait_by" => fn condvar_wait_by['a, T: Send + 'a](cv: &P::Condvar, guard: P::MutexGuard<'a, T>, deadline: Timestamp) -> Option<P::MutexGuard<'a, T>>;
    CondvarNotifyOne = "threads.condvar_notify_one" => fn condvar_notify_one(cv: &P::Condvar) -> ();
    CondvarNotifyAll = "threads.condvar_notify_all" => fn condvar_notify_all(cv: &P::Condvar) -> ();
    BarrierWaitBy = "threads.barrier_wait_by" => fn barrier_wait_by(b: &P::Barrier, deadline: Timestamp) -> Option<bool>;
}

calls! { Shm = Shm.shm, shm:
    Create = "shm.create" => fn create(name: &str, len: usize, pages: PageSize) -> io::Result<P::Region>;
    Open = "shm.open" => fn open(name: &str) -> io::Result<P::Region>;
    Unlink = "shm.unlink" => fn unlink(name: &str) -> io::Result<()>;
}

calls! { Env = Env.env, env:
    ArgsOs = "env.args_os" => fn args_os() -> Vec<OsString>;
    Var = "env.var" => fn var(key: &str) -> Option<String>;
    VarOs = "env.var_os" => fn var_os(key: &str) -> Option<OsString>;
    Vars = "env.vars" => fn vars() -> Vec<(OsString, OsString)>;
    TempDir = "env.temp_dir" => fn temp_dir() -> PathBuf;
    CurrentDir = "env.current_dir" => fn current_dir() -> io::Result<PathBuf>;
}

calls! { Os = Os.os, os:
    MmapAnon = "os.mmap_anon" => fn mmap_anon(len: usize, prot: Prot, flags: MapFlags) -> io::Result<P::Mapping>;
    MmapAnonAt = "os.mmap_anon_at" => fn mmap_anon_at(addr: usize, len: usize, prot: Prot, flags: MapFlags) -> io::Result<P::Mapping>;
    MmapFile = "os.mmap_file" => fn mmap_file(fd: &impl AsDescriptor<P>, offset: u64, len: usize, prot: Prot, flags: MapFlags) -> io::Result<P::Mapping>;
    Munmap = "os.munmap" => fn munmap(map: P::Mapping, range: Range<usize>) -> Result<Unmapped<P::Mapping>, HandBackError<P::Mapping>>;
    MunmapAdjacent = "os.munmap_adjacent" => fn munmap_adjacent(maps: Vec<P::Mapping>) -> Result<(), HandBackError<Vec<P::Mapping>>>;
    MmapFixed = "os.mmap_fixed" => fn mmap_fixed(reservation: P::Mapping, range: Range<usize>, fd: &impl AsDescriptor<P>, offset: u64, prot: Prot, flags: MapFlags) -> Result<P::Mapping, HandBackError<Vec<P::Mapping>>>;
    Mprotect = "os.mprotect" => fn mprotect(map: &P::Mapping, range: Range<usize>, prot: Prot) -> io::Result<()>;
    Msync = "os.msync" => fn msync(map: &P::Mapping, range: Range<usize>, flags: MsyncFlags) -> io::Result<()>;
    Mseal = "os.mseal" => fn mseal(map: &P::Mapping, range: Range<usize>) -> io::Result<()>;
    Madvise = "os.madvise" => fn madvise(map: &P::Mapping, range: Range<usize>, advice: Advice) -> io::Result<()>;
    MadvisePopulate = "os.madvise_populate" => fn madvise_populate(map: &P::Mapping, range: Range<usize>, write: bool) -> io::Result<()>;
    MadviseHugepage = "os.madvise_hugepage" => fn madvise_hugepage(map: &P::Mapping, range: Range<usize>, huge: bool) -> io::Result<()>;
    MadviseCollapse = "os.madvise_collapse" => fn madvise_collapse(map: &P::Mapping, range: Range<usize>) -> io::Result<()>;
    MadviseGuardInstall = "os.madvise_guard_install" => fn madvise_guard_install(map: &P::Mapping, range: Range<usize>) -> io::Result<()>;
    ProcessMadvise = "os.process_madvise" => fn process_madvise(pidfd: &impl AsDescriptor<P>, ranges: &[(usize, usize)], advice: ProcessAdvice) -> io::Result<usize>;
    Mincore = "os.mincore" => fn mincore(map: &P::Mapping, range: Range<usize>, out: &mut [u8]) -> io::Result<()>;
    MlockStack = "os.mlock_stack" => fn mlock_stack(stack: &ThreadStack, range: Range<usize>) -> io::Result<()>;
    MunlockStack = "os.munlock_stack" => fn munlock_stack(stack: &ThreadStack, range: Range<usize>) -> io::Result<()>;
    MincoreStack = "os.mincore_stack" => fn mincore_stack(stack: &ThreadStack, range: Range<usize>, out: &mut [u8]) -> io::Result<()>;
    PagemapScan = "os.pagemap_scan" => fn pagemap_scan(map: &P::Mapping, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport>;
    PagemapScanAddresses = "os.pagemap_scan_addresses" => fn pagemap_scan_addresses(addresses: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport>;
    Mlock = "os.mlock" => fn mlock(map: &P::Mapping, range: Range<usize>) -> io::Result<()>;
    Mlock2 = "os.mlock2" => fn mlock2(map: &P::Mapping, range: Range<usize>, on_fault: bool) -> io::Result<()>;
    Munlock = "os.munlock" => fn munlock(map: &P::Mapping, range: Range<usize>) -> io::Result<()>;
    Mlockall = "os.mlockall" => fn mlockall(flags: MlockAllFlags) -> io::Result<()>;
    Munlockall = "os.munlockall" => fn munlockall() -> io::Result<()>;
    Mbind = "os.mbind" => fn mbind(map: &P::Mapping, range: Range<usize>, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()>;
    SetMempolicy = "os.set_mempolicy" => fn set_mempolicy(policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()>;
    GetMempolicy = "os.get_mempolicy" => fn get_mempolicy() -> io::Result<ThreadMemPolicy>;
    MovePages = "os.move_pages" => fn move_pages(pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()>;
    MemfdCreate = "os.memfd_create" => fn memfd_create(name: &CStr, flags: MemfdFlags) -> io::Result<P::Fd>;
    AddSeals = "os.add_seals" => fn add_seals(fd: &impl AsDescriptor<P>, seals: Seals) -> io::Result<()>;
    GetSeals = "os.get_seals" => fn get_seals(fd: &impl AsDescriptor<P>) -> io::Result<Seals>;
    MemfdSecret = "os.memfd_secret" => fn memfd_secret() -> io::Result<P::Fd>;
    Dup = "os.dup" => fn dup(fd: &impl AsDescriptor<P>) -> io::Result<P::Fd>;
    DupCloexec = "os.dup_cloexec" => fn dup_cloexec(fd: &impl AsDescriptor<P>) -> io::Result<P::Fd>;
    FcntlGetfl = "os.fcntl_getfl" => fn fcntl_getfl(fd: &(impl AsDescriptor<P> + ?Sized)) -> io::Result<StatusFlags>;
    FcntlSetfl = "os.fcntl_setfl" => fn fcntl_setfl(fd: &(impl AsDescriptor<P> + ?Sized), flag: StatusFlag, on: bool) -> io::Result<()>;
    FcntlGetfd = "os.fcntl_getfd" => fn fcntl_getfd(fd: &impl AsDescriptor<P>) -> io::Result<i32>;
    KcmpFile = "os.kcmp_file" => fn kcmp_file(a: &impl AsDescriptor<P>, b: &impl AsDescriptor<P>) -> io::Result<Ordering>;
    Eventfd = "os.eventfd" => fn eventfd(initial: u32, flags: EventfdFlags) -> io::Result<P::Fd>;
    EventfdRead = "os.eventfd_read" => fn eventfd_read(fd: &(impl AsDescriptor<P> + ?Sized)) -> io::Result<Option<NonZeroU64>>;
    EventfdReadBy = "os.eventfd_read_by" => fn eventfd_read_by(fd: &(impl AsDescriptor<P> + ?Sized), deadline: Timestamp) -> io::Result<Option<NonZeroU64>>;
    EventfdWrite = "os.eventfd_write" => fn eventfd_write(fd: &(impl AsDescriptor<P> + ?Sized), n: u64) -> io::Result<Option<()>>;
    EventfdWriteBy = "os.eventfd_write_by" => fn eventfd_write_by(fd: &(impl AsDescriptor<P> + ?Sized), n: u64, deadline: Timestamp) -> io::Result<Option<()>>;
    ClockGettime = "os.clock_gettime" => fn clock_gettime(clock: WallClockId) -> WallTime;
    Getpid = "os.getpid" => fn getpid() -> Pid;
    Getppid = "os.getppid" => fn getppid() -> Pid;
    Gettid = "os.gettid" => fn gettid() -> Tid;
    Getpgrp = "os.getpgrp" => fn getpgrp() -> Pgid;
    PidfdOpen = "os.pidfd_open" => fn pidfd_open(pid: Pid) -> io::Result<P::Pidfd>;
    Getpgid = "os.getpgid" => fn getpgid(pid: Pid) -> io::Result<Pgid>;
    Setpgid = "os.setpgid" => fn setpgid(pid: Pid, pgid: Pgid) -> io::Result<()>;
    ProcessExists = "os.process_exists" => fn process_exists(pid: Pid) -> io::Result<bool>;
    PrctlSetPdeathsig = "os.prctl_set_pdeathsig" => fn prctl_set_pdeathsig(signal: Option<Signal>) -> io::Result<()>;
    PrctlSetName = "os.prctl_set_name" => fn prctl_set_name(name: &CStr) -> io::Result<()>;
    PrctlSetMemoryMerge = "os.prctl_set_memory_merge" => fn prctl_set_memory_merge(on: bool) -> io::Result<()>;
    PrctlGetMemoryMerge = "os.prctl_get_memory_merge" => fn prctl_get_memory_merge() -> io::Result<bool>;
    PrctlSetThpDisable = "os.prctl_set_thp_disable" => fn prctl_set_thp_disable(on: bool) -> io::Result<()>;
    PrctlGetThpDisable = "os.prctl_get_thp_disable" => fn prctl_get_thp_disable() -> io::Result<bool>;
    PthreadGetattrNp = "os.pthread_getattr_np" => fn pthread_getattr_np() -> io::Result<ThreadStack>;
    PthreadSelf = "os.pthread_self" => fn pthread_self() -> Pthread;
    WaitpidWall = "os.waitpid_wall" => fn waitpid_wall(pid: Pid) -> io::Result<Option<ExitStatus>>;
    WaitpidWallBy = "os.waitpid_wall_by" => fn waitpid_wall_by(pid: Pid, deadline: Timestamp) -> io::Result<Option<ExitStatus>>;
    Uname = "os.uname" => fn uname() -> io::Result<Uname>;
    Getrlimit = "os.getrlimit" => fn getrlimit(resource: RlimitResource) -> io::Result<Rlimit>;
    Setrlimit = "os.setrlimit" => fn setrlimit(resource: RlimitResource, limit: Rlimit) -> io::Result<()>;
    Geteuid = "os.geteuid" => fn geteuid() -> u32;
    Getuid = "os.getuid" => fn getuid() -> u32;
    Capget = "os.capget" => fn capget() -> io::Result<CapSet>;
    SchedSetaffinity = "os.sched_setaffinity" => fn sched_setaffinity(pid: Option<Pid>, set: &CpuSet) -> io::Result<()>;
    SchedGetaffinity = "os.sched_getaffinity" => fn sched_getaffinity(pid: Option<Pid>) -> io::Result<CpuSet>;
    SchedSetscheduler = "os.sched_setscheduler" => fn sched_setscheduler(pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()>;
    SchedGetscheduler = "os.sched_getscheduler" => fn sched_getscheduler(pid: Option<Pid>) -> io::Result<SchedPolicy>;
    SchedGetcpu = "os.sched_getcpu" => fn sched_getcpu() -> io::Result<u32>;
    Setpriority = "os.setpriority" => fn setpriority(pid: Option<Pid>, nice: i32) -> io::Result<()>;
    Umask = "os.umask" => fn umask() -> io::Result<u32>;
    PageSize = "os.page_size" => fn page_size() -> NonZeroUsize;
    CpuFeatures = "os.cpu_features" => fn cpu_features() -> CpuFeatures;
    FutexWaitBy = "os.futex_wait_by" => fn futex_wait_by(word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd>;
    FutexWake = "os.futex_wake" => fn futex_wake(word: &AtomicU32, n: u32) -> u32;
    SpinWaitBy = "os.spin_wait_by" => fn spin_wait_by(word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<u32>;
    SpinWait64By = "os.spin_wait64_by" => fn spin_wait64_by(word: &AtomicU64, expected: u64, deadline: Timestamp) -> Option<u64>;
    SpinUntilBy = "os.spin_until_by" => fn spin_until_by[T](watch: &[Watched<'_>], deadline: Timestamp, done: impl FnMut() -> Option<T>) -> Option<T>;
    Poll = "os.poll" => fn poll(entries: &mut [PollEntry<'_, P>]) -> io::Result<Option<NonZeroUsize>>;
    PollBy = "os.poll_by" => fn poll_by(entries: &mut [PollEntry<'_, P>], deadline: Timestamp) -> io::Result<Option<NonZeroUsize>>;
    PollerCreate = "os.poller_create" => fn poller_create() -> io::Result<P::Poller>;
    PollerAdd = "os.poller_add" => fn poller_add(p: &P::Poller, fd: &(impl AsDescriptor<P> + ?Sized), interest: Interest, token: Token) -> io::Result<()>;
    PollerModify = "os.poller_modify" => fn poller_modify(p: &P::Poller, fd: &(impl AsDescriptor<P> + ?Sized), interest: Interest, token: Token) -> io::Result<()>;
    PollerDelete = "os.poller_delete" => fn poller_delete(p: &P::Poller, fd: &(impl AsDescriptor<P> + ?Sized)) -> io::Result<()>;
    PollerWait = "os.poller_wait" => fn poller_wait['e](p: &P::Poller, events: &'e mut [Event]) -> io::Result<Option<&'e [Event]>>;
    PollerWaitBy = "os.poller_wait_by" => fn poller_wait_by['e](p: &P::Poller, events: &'e mut [Event], deadline: Timestamp) -> io::Result<Option<&'e [Event]>>;
    RingSetup = "os.ring_setup" => fn ring_setup(cfg: RingConfig) -> io::Result<P::Ring>;
    RingRegister = "os.ring_register" => fn ring_register(ring: &mut P::Ring, fd: &(impl AsDescriptor<P> + ?Sized)) -> io::Result<FixedFile>;
    RingUnregister = "os.ring_unregister" => fn ring_unregister(ring: &mut P::Ring, file: FixedFile) -> Result<(), HandBackError<FixedFile>>;
    RingRecvGroup = "os.ring_recv_group" => fn ring_recv_group(ring: &P::Ring) -> io::Result<Group>;
    RingNewRecvGroup = "os.ring_new_recv_group" => fn ring_new_recv_group(ring: &mut P::Ring, slots: u32) -> io::Result<Group>;
    RingTakeSlot = "os.ring_take_slot" => fn ring_take_slot(ring: &mut P::Ring) -> io::Result<Option<Slot>>;
    RingFill = "os.ring_fill" => fn ring_fill(ring: &mut P::Ring, slot: &mut Slot, bytes: &[u8]) -> io::Result<usize>;
    RingFillAt = "os.ring_fill_at" => fn ring_fill_at(ring: &mut P::Ring, slot: &mut Slot, at: usize, bytes: &[u8]) -> io::Result<usize>;
    RingSetLen = "os.ring_set_len" => fn ring_set_len(ring: &mut P::Ring, slot: &mut Slot, len: usize) -> io::Result<()>;
    RingSlotBytesMut = "os.ring_slot_bytes_mut" => fn ring_slot_bytes_mut['r](ring: &'r mut P::Ring, slot: &Slot) -> io::Result<&'r mut [u8]>;
    RingGiveBack = "os.ring_give_back" => fn ring_give_back(ring: &mut P::Ring, slot: Slot) -> Result<(), HandBackError<Slot>>;
    RingStats = "os.ring_stats" => fn ring_stats(ring: &P::Ring) -> io::Result<RingStats>;
    RingPush = "os.ring_push" => fn ring_push['f](ring: &mut P::Ring, op: RingOp<'f>) -> Result<(), HandBackError<RingOp<'f>>>;
    RingPushChain = "os.ring_push_chain" => fn ring_push_chain['f, const N: usize](ring: &mut P::Ring, ops: [RingOp<'f>; N]) -> Result<(), HandBackError<[RingOp<'f>; N]>>;
    RingPushOrSubmit = "os.ring_push_or_submit" => fn ring_push_or_submit['f](ring: &mut P::Ring, op: RingOp<'f>) -> Result<(), HandBackError<RingOp<'f>>>;
    RingSubmit = "os.ring_submit" => fn ring_submit(ring: &mut P::Ring) -> io::Result<u32>;
    RingEnterBy = "os.ring_enter_by" => fn ring_enter_by(ring: &mut P::Ring, wait_for: u32, deadline: Timestamp) -> io::Result<Option<u32>>;
    RingNext = "os.ring_next" => fn ring_next['r](ring: &'r mut P::Ring) -> io::Result<Option<P::Completion<'r>>>;
    NvmeIdentify = "os.nvme_identify" => fn nvme_identify(fd: &impl AsDescriptor<P>, cns: Cns) -> io::Result<IdentifyPage>;
    NvmeNamespace = "os.nvme_namespace" => fn nvme_namespace(fd: &impl AsDescriptor<P>) -> io::Result<NvmeNamespace>;
    ; unsafe:
    ProcessMadviseDiscard = "os.process_madvise_discard" => fn process_madvise_discard(pidfd: &impl AsDescriptor<P>, ranges: &[(usize, usize)], advice: DiscardAdvice) -> io::Result<usize>;
    CloneVm = "os.clone_vm" => fn clone_vm(body: extern "C" fn(*mut c_void) -> c_int, arg: *mut c_void, stack: &P::Mapping, flags: CloneVm) -> io::Result<Pid>;
    IommufdOption = "os.iommufd_option" => fn iommufd_option(iommufd: &impl AsDescriptor<P>, option: IommuOption, object_id: u32, set: Option<u64>) -> io::Result<u64>;
    IommufdIovaRanges = "os.iommufd_iova_ranges" => fn iommufd_iova_ranges(iommufd: &impl AsDescriptor<P>, ioas_id: u32) -> io::Result<IovaRanges>;
    IommufdMap = "os.iommufd_map" => fn iommufd_map(iommufd: &impl AsDescriptor<P>, ioas_id: u32, map: &P::Mapping, range: Range<usize>, iova: u64, flags: IoasMapFlags) -> io::Result<u64>;
    IommufdUnmap = "os.iommufd_unmap" => fn iommufd_unmap(iommufd: &impl AsDescriptor<P>, ioas_id: u32, iova: u64, length: u64) -> io::Result<u64>;
    DflPortDmaMap = "os.dfl_port_dma_map" => fn dfl_port_dma_map(port: &impl AsDescriptor<P>, map: &P::Mapping, range: Range<usize>) -> io::Result<u64>;
    DflPortDmaUnmap = "os.dfl_port_dma_unmap" => fn dfl_port_dma_unmap(port: &impl AsDescriptor<P>, iova: u64) -> io::Result<()>;
}

mod net_calls;
mod processes_calls;
mod signals_calls;
pub use self::net_calls::net;
pub use self::processes_calls::processes;
pub use self::signals_calls::signals;

calls! { Loader = Loader.loader, loader:
    InProcess = "loader.in_process" => fn in_process(soname: &CStr) -> Option<Library>;
    MainProgram = "loader.main_program" => fn main_program() -> Library;
    Symbol = "loader.symbol" => fn symbol(lib: Library, name: &CStr) -> Option<NonNull<c_void>>;
    VersionedSymbol = "loader.versioned_symbol" => fn versioned_symbol(lib: Library, name: &CStr, version: &CStr) -> Option<NonNull<c_void>>;
    GlobalSymbol = "loader.global_symbol" => fn global_symbol(name: &CStr) -> Option<NonNull<c_void>>;
    GlobalVersionedSymbol = "loader.global_versioned_symbol" => fn global_versioned_symbol(name: &CStr, version: &CStr) -> Option<NonNull<c_void>>;
    ObjectOf = "loader.object_of" => fn object_of(lib: Library) -> LoadedObject;
    ObjectAt = "loader.object_at" => fn object_at(addr: NonNull<c_void>) -> Option<LoadedObject>;
    IsUndefinedAt = "loader.is_undefined_at" => fn is_undefined_at(addr: NonNull<c_void>) -> bool;
    FileOf = "loader.file_of" => fn file_of(obj: LoadedObject) -> Option<PathBuf>;
    MappedFileAt = "loader.mapped_file_at" => fn mapped_file_at(addr: NonNull<c_void>) -> Option<PathBuf>;
    SymbolAt = "loader.symbol_at" => fn symbol_at(addr: NonNull<c_void>) -> Option<CString>;
    LinkMap = "loader.link_map" => fn link_map() -> Vec<LoadedObject>;
    ; unsafe:
    Open = "loader.open" => fn open(soname: &CStr, flags: LoadFlags) -> Result<Library, LoadFailure>;
}

#[cfg(all(test, feature = "macros"))]
mod tests {
    use super::{World, env, fs, loader, net, os, processes, random, shm, signals, threads};
    use crate::{Port, Table};

    /// `sites!` checks a row's call against its own list, since a proc macro cannot read this
    /// crate: the list and the markers must name the same calls.
    #[test]
    fn the_macros_calls_are_the_markers() {
        let mut markers: Vec<&str> = [
            fs::ENTRIES,
            shm::ENTRIES,
            env::ENTRIES,
            os::ENTRIES,
            net::ENTRIES,
            processes::ENTRIES,
            signals::ENTRIES,
            loader::ENTRIES,
            random::ENTRIES,
            threads::ENTRIES,
        ]
        .concat();
        let mut listed: Vec<&str> = worldports_macros::call_entries!().to_vec();
        markers.sort_unstable();
        listed.sort_unstable();
        assert_eq!(listed, markers);
    }

    /// `sites!` refuses a library named as a part: its list must be `World`'s parts. The names
    /// below are `World`'s accessors, which `accessors` compiles against.
    #[test]
    fn the_macros_part_names_are_the_worlds() {
        const PARTS: [&str; 13] = ["clock", "fs", "env", "os", "net", "processes", "signals", "shm", "loader", "random", "threads", "endpoint", "store"];
        let mut listed: Vec<&str> = worldports_macros::part_names!().to_vec();
        listed.sort_unstable();
        let mut parts = PARTS.to_vec();
        parts.sort_unstable();
        assert_eq!(listed, parts);
    }

    /// Names each of `World`'s part accessors, so a renamed or removed one fails to compile here.
    /// An added part is not caught: it compiles here, and `PARTS` and the macros' list stay as
    /// they were. Adding one means adding it to both by hand.
    #[expect(dead_code, reason = "compiled for its names, never called")]
    fn accessors<W: World, P: Port, T: Table>(w: &W) {
        let _ = (w.clock(), w.fs(), w.env(), w.os(), w.net(), w.processes(), w.signals(), w.shm(), w.loader(), w.random(), w.threads());
        let _ = (W::endpoint::<P>, W::store::<T>);
    }
}
