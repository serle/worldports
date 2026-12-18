//! `Host`'s loader: `dlopen`, `dlsym` and the link map, through the C library, over a `Kernel`.

use core::{
    ffi::{CStr, c_int, c_void},
    fmt,
    ptr::{self, NonNull},
};

use std::{
    borrow::ToOwned,
    boxed::Box,
    ffi::{CString, OsStr},
    format, fs, io,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    string::String,
    vec::Vec,
};

use crate::{
    Kernel, Linux, TypedCall,
    kept::Kept,
    kernel::{Entered, RawCall, refused, sure, sure_real},
    linux::loader as raw,
};
use worldports::{Issuer, Library, LoadFailure, LoadFlags, LoadedObject, Loader, SystemCall, loader_calls};

mod list_object;
mod set;

/// [`Host`]'s loader: the real dynamic linker, each call told to its kernel. Zero-sized over
/// [`Linux`].
///
/// No call of the dynamic linker is a `Kernel` method: a kernel admits or refuses them all as
/// [`RawCall::DynamicLinker`], and a simulator answers them in a loader of its own. A refused
/// [`open`](Loader::open) answers as a file the linker could not open: [`LoadFailure::Absent`] for
/// `ENOENT`, [`LoadFailure::NotLoaded`] for any other error, and a refused
/// [`open_set`](Loader::open_set) as a refused `open` of the set's first member. No other call
/// can be refused.
///
/// **A set** ([`open_set`](Loader::open_set)) is opened through a list object: the bytes of a
/// shared object with no code that needs each member, written to a memory file
/// (`memfd_create`), sealed, and opened by the file's path under `/proc/self/fd`. So a set needs
/// `memfd_create` allowed and `/proc` mounted, and answers [`LoadFailure::NotLoaded`], saying
/// which was refused, where either is not; nothing else is tried. The memory file's descriptor
/// stays open for the rest of the process, one for each distinct list of members: the list
/// object is in the link map under that path, and a list asked for again is answered the set
/// already open. The kernel is told of the descriptor as a resource kept
/// ([`Leaked::Fd`](crate::Leaked::Fd)).
///
/// ```
/// use worldports::{LoadFailure, LoadFlags, prelude::*};
/// use worldports_host::Host;
///
/// let loader = Host.loader();
/// // SAFETY: both are the C library's own files, already in this process or built to be
/// // loaded into any; a set's list object holds no code.
/// let set = unsafe { loader.open_set(&[c"libm.so.6", c"libc.so.6"], LoadFlags::standard()) }?;
/// let maths = loader.in_process(c"libm.so.6").expect("a member of an open set is loaded");
/// let cos = loader.symbol(maths, c"cos").expect("the maths library defines cos");
/// assert_eq!(loader.symbol(set, c"cos"), Some(cos)); // the set finds what its members define
/// # Ok::<(), LoadFailure>(())
/// ```
///
/// **After `fork`.** Its own state (the issuer, the handles it handed out, the names it copied)
/// is kept without a lock, so a forked child of a threaded program binds symbols safely, as with
/// a bare `dlsym`, whose lock glibc resets in the child. The calls that walk the link map
/// (`link_map`, `object_at`, `symbol_at`, `is_undefined_at`) go through `dl_iterate_phdr`,
/// whose lock glibc does not reset: in such a child they wait forever if another thread of the
/// parent was walking the link map at the fork. A child that needs them is forked from one
/// thread, or `exec`s.
///
/// [`Host`]: struct@crate::Host
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct DlLoader<K: Kernel = Linux> {
    kernel: K,
}

/// [`DlLoader`](struct@DlLoader) over [`Linux`], as a value: `loader: DlLoader`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `loader: DlLoader`")]
pub const DlLoader: DlLoader = DlLoader { kernel: Linux };

const _: () = assert!(size_of::<DlLoader>() == 0, "`DlLoader` is zero-sized over Linux");

/// The id `DlLoader` puts on its tokens: one [`Issuer::fresh`], taken on first use and kept
/// for the process (every `DlLoader` is the one real linker).
///
/// It is kept without a lock ([`Kept`]), not in a `OnceLock`, so a child forked while another
/// thread was taking it never waits on an initialisation that thread will not finish there. Two
/// threads that race to take it agree on the first one kept.
fn issuer() -> Issuer {
    static ISSUER: Kept<Issuer> = Kept::new();
    *ISSUER.find_or_add(|_| true, Issuer::fresh)
}

/// Every handle `DlLoader` has handed out in a [`Library`]: those of `open`, `open_set`, `in_process`
/// and `main_program`. A `Library` is made by safe code from any number, so the issuer alone does
/// not prove a token's handle is real; `dlsym` and `dlinfo` read through it, so a handle not in
/// this set never reaches them. A handle is never closed, so the set only grows, by one entry
/// per library the process loads; it is read when a symbol is bound, not on a hot path.
///
/// It takes no lock, so a child forked while another thread was binding a library finds it whole
/// and usable (a lock would be inherited held, and the child's first lookup would deadlock).
static ISSUED: Kept<usize> = Kept::new();

/// Returns `name` as a string kept for the rest of the process, one copy per distinct name.
///
/// A [`LoadedObject`] is `Copy` and may sit in a `static`, so the name it holds must outlive the
/// object, which `dlclose` may unload while the token lives. A link map's own `l_name` is freed
/// with it, so a token never keeps that pointer.
///
/// Like [`ISSUED`], the names are kept without a lock, so a forked child reads them safely.
fn interned(name: &CStr) -> &'static CStr {
    static NAMES: Kept<Box<CStr>> = Kept::new();
    NAMES.find_or_add(|kept| **kept == *name, || name.to_owned().into_boxed_c_str())
}

/// `Host`'s token for the object whose dynamic section is at `dynamic`, named `name`: the
/// dynamic section's address is the object's identity (the link map's `l_ld`, which both the
/// link map and `dl_iterate_phdr` give), and an empty name (the main program's) is none.
fn token(dynamic: usize, name: &CStr) -> LoadedObject {
    LoadedObject::new(dynamic, issuer(), (!name.is_empty()).then(|| interned(name)))
}

/// Refuses a token another world issued: its address is not a handle or a link map of this
/// process's loader, so `Host` must never pass it to `dlsym` or read through it.
#[track_caller]
fn own(by: Issuer, call: &str) {
    assert!(
        by == issuer(),
        "`Host.loader().{call}(..)` was given a library or object of another world: a token is answered by the world that issued it"
    );
}

/// The `dlopen` handle `lib` holds, after refusing a token this loader did not hand out: one of
/// another world, or one made with this loader's issuer around a number that is no handle.
/// Tokens are `Copy` integers so a process-wide `static` cache can hold them in every world;
/// each was minted with `expose_provenance`, so the pointer is rebuilt with that provenance.
#[track_caller]
fn handle(lib: Library, call: &str) -> NonNull<c_void> {
    own(lib.issuer(), call);
    let issued = ISSUED.find(|h| *h == lib.raw()).is_some();
    assert!(
        issued,
        "`Host.loader().{call}(..)` was given a library this loader did not hand out ({lib:?}): only a token from `open`, `open_set`, `in_process` or `main_program` names a handle"
    );
    NonNull::new(ptr::with_exposed_provenance_mut(lib.raw())).unwrap_or_else(|| unreachable!("a handle the loader handed out is non-null"))
}

/// A library token for the handle `h`, recorded as handed out.
fn library(h: NonNull<c_void>) -> Library {
    let raw = h.as_ptr().expose_provenance();
    ISSUED.find_or_add(|h| *h == raw, || raw);
    Library::new(raw, issuer())
}

/// The marker glibc's `dlerror()` puts after the name of a file it found on no search path.
const NOT_FOUND: &str = ": cannot open shared object file: No such file or directory";

/// The failure a refused `open(soname)` answers: the linker's own for a file it could not open,
/// with the refusal's error as its cause.
fn refusal(soname: &CStr, e: &io::Error) -> LoadFailure {
    let reason = format!("{}: cannot open shared object file: {e}", soname.to_string_lossy());
    let soname = soname.to_owned();
    if e.raw_os_error() == Some(libc::ENOENT) {
        LoadFailure::Absent { soname, reason }
    } else {
        LoadFailure::NotLoaded { soname, reason }
    }
}

/// A failed `open` as [`Kernel::leave`] is told of it: `ENOENT` for a file found nowhere, and no
/// code for one that did not load.
fn told_failure(failure: &LoadFailure) -> io::Error {
    match failure {
        LoadFailure::Absent { .. } => io::Error::from_raw_os_error(libc::ENOENT),
        _ => io::Error::from(io::ErrorKind::Other),
    }
}

/// Sorts a failed `dlopen(soname)` by the loader's text: [`LoadFailure::Absent`] when the file
/// `soname` itself was found nowhere, [`LoadFailure::NotLoaded`] for anything else, including a
/// dependency found nowhere (whose name, not `soname`, begins the text).
///
/// The text is glibc's in the C locale. `dlerror()` translates it (`_()` and `strerror`), so in a
/// program that called `setlocale(LC_ALL, "")` under a translated locale a missing file reads as
/// `NotLoaded`.
fn failure(soname: &CStr, reason: String) -> LoadFailure {
    let absent = reason.strip_prefix(&*soname.to_string_lossy()).is_some_and(|rest| rest == NOT_FOUND);
    let soname = soname.to_owned();
    if absent {
        LoadFailure::Absent { soname, reason }
    } else {
        LoadFailure::NotLoaded { soname, reason }
    }
}

/// A reference this call holds on the object at an address, so what `dladdr` answers about it
/// (its symbol table, its strings) stays live until the answer is copied out, even if another
/// thread `dlclose`s the object meanwhile. Its drop is the finaliser that ends that guarantee:
/// it gives the reference back (`dlclose`), and from then on the address means something only
/// while some other holder keeps the object loaded. `symbol_at` and `is_undefined_at` copy their
/// answer before it drops.
struct Pinned(NonNull<c_void>);

impl Pinned {
    /// Takes a reference on the loaded object holding `addr`: `None` when none does, or when the
    /// object was unloaded before the reference was taken.
    fn at(addr: NonNull<c_void>) -> Option<Self> {
        let (dynamic, name) = raw::holding_object(addr)?;
        let (name, flags) = if name.is_empty() {
            (None, libc::RTLD_NOW)
        } else {
            (Some(name.as_c_str()), libc::RTLD_NOW | libc::RTLD_NOLOAD)
        };
        // SAFETY: the main program is loaded already, and `RTLD_NOLOAD` loads nothing: the call
        // only takes a reference on an object already in the link map, so no initialiser runs.
        let pinned = Self(unsafe { raw::dlopen(name, flags) }.ok()?);
        // SAFETY: `pinned` holds a live handle.
        let (now, _) = unsafe { raw::link_map(pinned.0) }?;
        // Another object of the same name may have replaced the one at `addr`: then no answer.
        (now == dynamic).then_some(pinned)
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        // SAFETY: the handle `Pinned::at`'s `dlopen` returned, whose reference this owns, given
        // back once.
        unsafe { raw::dlclose(self.0) };
    }
}

impl<K: Kernel> DlLoader<K> {
    /// Returns the loader over `kernel`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(kernel: K) -> Self {
        Self { kernel }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }

    /// Lends `kernel` as the loader over it, for as long as the kernel lives.
    #[inline]
    pub(crate) const fn lend(kernel: &K) -> &Self {
        // SAFETY: `DlLoader<K>` is `#[repr(transparent)]` over its one field, a `K`, so a valid,
        // aligned reference to a `K` is one to a `DlLoader<K>`, for the same lifetime.
        unsafe { &*ptr::from_ref(kernel).cast::<Self>() }
    }

    /// Makes the typed call `C`, which cannot fail, around the dynamic linker's `body`.
    ///
    /// # Panics
    ///
    /// When the kernel refuses the call, or does not admit [`RawCall::DynamicLinker`].
    #[inline]
    #[track_caller]
    fn linked<C: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> T) -> T {
        sure_real::<K, C, T>(&self.kernel, RawCall::DynamicLinker, detail, body)
    }
}

impl<K: Kernel> fmt::Debug for DlLoader<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DlLoader")
    }
}

/// `dlopen(soname, flags)`.
///
/// # Safety
///
/// As [`Loader::open`]'s, for whatever `flags` lets it load (with `RTLD_NOLOAD`, nothing).
unsafe fn dlopen(soname: &CStr, flags: c_int) -> Result<Library, LoadFailure> {
    // SAFETY: what a load runs is this fn's caller's to vouch for (`# Safety`).
    unsafe { raw::dlopen(Some(soname), flags) }.map(library).map_err(|reason| failure(soname, reason))
}

// SAFETY: every lookup is `dlsym`/`dlvsym` on a handle this loader handed out (or on
// `RTLD_DEFAULT`), so each address it answers is the dynamic linker's own definition of the name,
// and no handle is ever closed, so it stays live; `in_process` and `open` answer only handles
// `dlopen` returned. A kernel only refuses a call or lets it run.
unsafe impl<K: Kernel> Loader for DlLoader<K> {
    #[inline]
    fn issuer(&self) -> Issuer {
        issuer()
    }

    #[inline]
    #[track_caller]
    fn in_process(&self, soname: &CStr) -> Option<Library> {
        self.linked::<loader_calls::InProcess, _>(&|f| write!(f, "{soname:?}"), || {
            // SAFETY: `RTLD_NOLOAD` loads nothing, so no initialiser runs and no new symbol
            // arrives: the call only finds a library already in the link map.
            unsafe { dlopen(soname, libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NOLOAD) }.ok()
        })
    }
    #[inline]
    #[track_caller]
    unsafe fn open(&self, soname: &CStr, flags: LoadFlags) -> Result<Library, LoadFailure> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{soname:?}, {flags:?}");
        let call = TypedCall::system::<loader_calls::Open>(&detail);
        if let Err(e) = self.kernel.enter(&call) {
            return Err(refusal(soname, &e));
        }
        let entered = Entered::new(&self.kernel, &call);
        let answer = if self.kernel.admits_real(RawCall::DynamicLinker) {
            // SAFETY: this fn's caller upholds `Loader::open`'s `# Safety`, which `dlopen`'s repeats.
            unsafe { dlopen(soname, flags.bits()) }
        } else {
            Err(refusal(soname, &refused(RawCall::DynamicLinker)))
        };
        match &answer {
            Ok(_) => entered.leave(Ok(())),
            Err(failure) => entered.leave(Err(&told_failure(failure))),
        }
        answer
    }
    #[track_caller]
    unsafe fn open_set(&self, members: &[&CStr], flags: LoadFlags) -> Result<Library, LoadFailure> {
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{members:?}, {flags:?}");
        let call = TypedCall::system::<loader_calls::OpenSet>(&detail);
        if let Err(e) = self.kernel.enter(&call) {
            return Err(set::refusal(members, &e));
        }
        let entered = Entered::new(&self.kernel, &call);
        let answer = if self.kernel.admits_real(RawCall::DynamicLinker) {
            // SAFETY: this fn's caller upholds `Loader::open_set`'s `# Safety`, which `set::open`'s repeats.
            unsafe { set::open(&self.kernel, members, flags.bits()) }
        } else {
            Err(set::refusal(members, &refused(RawCall::DynamicLinker)))
        };
        match &answer {
            Ok(_) => entered.leave(Ok(())),
            Err(failure) => entered.leave(Err(&told_failure(failure))),
        }
        answer
    }
    #[inline]
    #[track_caller]
    fn main_program(&self) -> Library {
        self.linked::<loader_calls::MainProgram, _>(&|_| Ok(()), || {
            // SAFETY: the main program is loaded already, so nothing is loaded and no initialiser runs.
            library(unsafe { raw::dlopen(None, libc::RTLD_NOW) }.unwrap_or_else(|e| unreachable!("dlopen(NULL) answers the main program: {e}")))
        })
    }
    #[inline]
    #[track_caller]
    fn symbol(&self, lib: Library, name: &CStr) -> Option<NonNull<c_void>> {
        let handle = handle(lib, "symbol");
        self.linked::<loader_calls::Symbol, _>(&|f| write!(f, "{lib:?}, {name:?}"), || {
            // SAFETY: `handle` refuses any token whose handle this loader's `dlopen` did not
            // return; a returned handle is never closed.
            unsafe { raw::dlsym(Some(handle), name, None) }
        })
    }
    #[inline]
    #[track_caller]
    fn versioned_symbol(&self, lib: Library, name: &CStr, version: &CStr) -> Option<NonNull<c_void>> {
        let handle = handle(lib, "versioned_symbol");
        self.linked::<loader_calls::VersionedSymbol, _>(&|f| write!(f, "{lib:?}, {name:?}, {version:?}"), || {
            // SAFETY: as `symbol`.
            unsafe { raw::dlsym(Some(handle), name, Some(version)) }
        })
    }
    #[inline]
    #[track_caller]
    fn global_symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
        self.linked::<loader_calls::GlobalSymbol, _>(&|f| write!(f, "{name:?}"), || {
            // SAFETY: the global scope needs no handle.
            unsafe { raw::dlsym(None, name, None) }
        })
    }
    #[inline]
    #[track_caller]
    fn global_versioned_symbol(&self, name: &CStr, version: &CStr) -> Option<NonNull<c_void>> {
        self.linked::<loader_calls::GlobalVersionedSymbol, _>(&|f| write!(f, "{name:?}, {version:?}"), || {
            // SAFETY: as `global_symbol`.
            unsafe { raw::dlsym(None, name, Some(version)) }
        })
    }
    #[track_caller]
    fn object_of(&self, lib: Library) -> LoadedObject {
        let handle = handle(lib, "object_of");
        self.linked::<loader_calls::ObjectOf, _>(&|f| write!(f, "{lib:?}"), || {
            // SAFETY: as `symbol`: a handle this loader's `dlopen` returned, never closed.
            let (dynamic, name) = unsafe { raw::link_map(handle) }.unwrap_or_else(|| unreachable!("dlinfo(RTLD_DI_LINKMAP) answers a live handle"));
            token(dynamic, &name)
        })
    }
    #[track_caller]
    fn object_at(&self, addr: NonNull<c_void>) -> Option<LoadedObject> {
        self.linked::<loader_calls::ObjectAt, _>(&|f| write!(f, "{addr:p}"), || raw::holding_object(addr).map(|(dynamic, name)| token(dynamic, &name)))
    }
    #[track_caller]
    fn is_undefined_at(&self, addr: NonNull<c_void>) -> bool {
        self.linked::<loader_calls::IsUndefinedAt, _>(&|f| write!(f, "{addr:p}"), || {
            // Held to the end of the read; its drop (`dlclose`) ends what `addr` is known to mean.
            let Some(_held) = Pinned::at(addr) else { return false };
            // SAFETY: `_held` keeps the object holding `addr` loaded for the call.
            unsafe { raw::is_undefined_at(addr) }
        })
    }
    #[track_caller]
    fn file_of(&self, obj: LoadedObject) -> Option<PathBuf> {
        own(obj.issuer(), "file_of");
        // The token holds its name: no call is made.
        sure::<K, loader_calls::FileOf, _>(&self.kernel, &|f| write!(f, "{obj:?}"), || obj.name().map(|name| PathBuf::from(OsStr::from_bytes(name.to_bytes()))))
    }
    #[track_caller]
    fn mapped_file_at(&self, addr: NonNull<c_void>) -> Option<PathBuf> {
        sure_real::<K, loader_calls::MappedFileAt, _>(&self.kernel, RawCall::StdFile, &|f| write!(f, "{addr:p}"), || {
            mapping_at(&fs::read("/proc/self/maps").ok()?, addr.as_ptr().addr())
        })
    }
    #[track_caller]
    fn symbol_at(&self, addr: NonNull<c_void>) -> Option<CString> {
        self.linked::<loader_calls::SymbolAt, _>(&|f| write!(f, "{addr:p}"), || {
            // Held until the name is copied; its drop (`dlclose`) ends what `addr` is known to mean.
            let _held = Pinned::at(addr)?;
            // SAFETY: `_held` keeps the object holding `addr` loaded for the call.
            unsafe { raw::symbol_at(addr) }
        })
    }
    #[track_caller]
    fn link_map(&self) -> Vec<LoadedObject> {
        self.linked::<loader_calls::LinkMap, _>(&|_| Ok(()), || raw::objects().iter().map(|(dynamic, name)| token(*dynamic, name)).collect())
    }
}

/// The file `/proc/self/maps` (`maps`) maps over `addr`: the line whose range holds it, its
/// path absolute, a ` (deleted)` suffix removed. The map is read as bytes, since a path need
/// not be UTF-8.
#[must_use]
pub(crate) fn mapping_at(maps: &[u8], addr: usize) -> Option<PathBuf> {
    let hex = |b: &[u8]| usize::from_str_radix(core::str::from_utf8(b).ok()?, 16).ok();
    maps.split(|&b| b == b'\n').find_map(|l| {
        let mut f = l.splitn(6, |&b| b == b' ');
        let mut range = f.next()?.splitn(2, |&b| b == b'-');
        let (lo, hi) = (hex(range.next()?)?, hex(range.next()?)?);
        let path = f.nth(4)?.trim_ascii_start();
        let path = path.strip_suffix(b" (deleted)").unwrap_or(path);
        (lo <= addr && addr < hi && path.starts_with(b"/")).then(|| PathBuf::from(OsStr::from_bytes(path)))
    })
}

#[cfg(test)]
mod tests {
    use core::ptr;
    use std::path::Path;

    use worldports::LoadFailure;

    use super::{failure, mapping_at};
    use crate::Host;
    use worldports::{Loader, World};

    /// A name is kept once: interning it again finds the first copy, and another name is
    /// another copy.
    #[test]
    fn a_name_is_kept_once() {
        let first = super::interned(c"libquotes.so.1");
        assert_eq!(first, c"libquotes.so.1");
        assert!(ptr::eq(first, super::interned(c"libquotes.so.1")));
        assert_eq!(super::interned(c"libspx.so.2"), c"libspx.so.2");
    }

    /// A child forked while another thread binds libraries looks a symbol up without waiting:
    /// the handle set and the names take no lock a fork could leave held.
    #[test]
    #[cfg_attr(miri, ignore = "fork and dlopen are foreign calls Miri cannot make")]
    fn a_forked_child_looks_up_while_its_parent_binds() {
        use core::sync::atomic::{AtomicBool, Ordering};
        use std::{thread, time::Duration};

        // The kernel check `loader()` makes in debug builds is a `OnceLock`: a child forked while
        // a thread runs its first check would wait on it forever (worldports.md, "`Host`'s state
        // in a forked child"). Made once here, it is only read after.
        let _ = crate::running_kernel();
        let stop = AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let l = Host.loader();
                    let lib = l.in_process(c"libc.so.6").expect("the C library");
                    let _ = l.symbol(lib, c"getpid");
                }
            });
            let forks = || {
                for _ in 0..20 {
                    // SAFETY: the child calls only lock-free lookups and the loader (whose lock glibc
                    // resets in a child), then `_exit`s without unwinding or running destructors.
                    let pid = unsafe { libc::fork() };
                    assert!(pid >= 0, "fork failed");
                    if pid == 0 {
                        let l = Host.loader();
                        let ok = l.in_process(c"libc.so.6").and_then(|lib| l.symbol(lib, c"getpid")).is_some();
                        // SAFETY: ends the child at once, as a forked child of a threaded process must.
                        unsafe { libc::_exit(if ok { 0 } else { 1 }) };
                    }
                    let mut status = 0;
                    let mut waited = 0;
                    loop {
                        // SAFETY: `pid` is this process's child; `status` is writable.
                        let r = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
                        if r == pid {
                            break;
                        }
                        waited += 1;
                        if waited > 500 {
                            // SAFETY: `pid` is this process's own child, unreaped.
                            unsafe { libc::kill(pid, libc::SIGKILL) };
                            return Err("the child did not finish in 5 s: a lock inherited held");
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    if !(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0) {
                        return Err("the child's lookup failed");
                    }
                }
                Ok(())
            };
            let outcome = forks();
            stop.store(true, Ordering::Relaxed);
            outcome.expect("every child bound its symbol");
        });
    }

    #[test]
    fn a_mapping_names_its_file_without_the_deleted_mark() {
        let maps = b"7f00-7f10 r-xp 00000000 08:01 12 /usr/lib/libibverbs.so.1.15.61.0\n7f10-7f20 rw-s 00000000 00:01 9 /dev/shm/x (deleted)\n7f20-7f30 rw-p 00000000 00:00 0 \n";
        assert_eq!(mapping_at(maps, 0x7f05).as_deref(), Some(Path::new("/usr/lib/libibverbs.so.1.15.61.0")));
        assert_eq!(mapping_at(maps, 0x7f15).as_deref(), Some(Path::new("/dev/shm/x")));
        assert_eq!(mapping_at(maps, 0x7f25), None);
        assert_eq!(mapping_at(maps, 0x8000), None);
        assert_eq!(mapping_at(maps, 0x7f10).as_deref(), Some(Path::new("/dev/shm/x")), "a range ends before its upper bound");
    }

    #[test]
    fn a_mapping_whose_path_is_not_utf8_is_still_read() {
        let maps = b"7f00-7f10 r-xp 00000000 08:01 12 /opt/caf\xe9/libx.so.1\n7f10-7f20 r-xp 00000000 08:01 13 /usr/lib/liby.so.2\n";
        assert_eq!(mapping_at(maps, 0x7f05).map(|p| p.into_os_string().into_encoded_bytes()), Some(b"/opt/caf\xe9/libx.so.1".to_vec()));
        assert_eq!(mapping_at(maps, 0x7f15).as_deref(), Some(Path::new("/usr/lib/liby.so.2")));
    }

    #[test]
    fn a_missing_file_is_absent_and_a_missing_dependency_is_not_loaded() {
        let absent = failure(c"libnone.so.9", "libnone.so.9: cannot open shared object file: No such file or directory".into());
        assert!(matches!(absent, LoadFailure::Absent { .. }), "{absent:?}");
        let dependency = failure(c"libhas.so.1", "libdep.so.3: cannot open shared object file: No such file or directory".into());
        assert!(matches!(dependency, LoadFailure::NotLoaded { .. }), "{dependency:?}");
        let class = failure(c"/tmp/lib32.so", "/tmp/lib32.so: wrong ELF class: ELFCLASS32".into());
        assert!(matches!(class, LoadFailure::NotLoaded { .. }), "{class:?}");
    }
}
