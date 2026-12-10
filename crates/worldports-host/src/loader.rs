//! `Host`'s loader: `dlopen`, `dlsym` and the link map, through the C library.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{
    ffi::{CStr, c_int, c_void},
    ptr::{self, NonNull},
};

use std::{
    borrow::ToOwned,
    boxed::Box,
    ffi::{CString, OsStr},
    fs,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    string::String,
    vec::Vec,
};

use crate::kept::Kept;
use crate::linux::loader as raw;
use worldports::{Issuer, Library, LoadFailure, LoadFlags, LoadedObject, Loader};

/// [`Host`]'s loader: the real dynamic linker.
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DlLoader;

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

/// Every handle `DlLoader` has handed out in a [`Library`]: those of `open`, `in_process` and
/// `main_program`. A `Library` is made by safe code from any number, so the issuer alone does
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
        "`Host.loader().{call}(..)` was given a library this loader did not hand out ({lib:?}): only a token from `open`, `in_process` or `main_program` names a handle"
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

impl DlLoader {
    /// `dlopen(soname, flags)`.
    ///
    /// # Safety
    ///
    /// As [`Loader::open`]'s, for whatever `flags` lets it load (with `RTLD_NOLOAD`, nothing).
    unsafe fn dlopen(soname: &CStr, flags: c_int) -> Result<Library, LoadFailure> {
        // SAFETY: what a load runs is this fn's caller's to vouch for (`# Safety`).
        unsafe { raw::dlopen(Some(soname), flags) }.map(library).map_err(|reason| failure(soname, reason))
    }
}

// SAFETY: every lookup is `dlsym`/`dlvsym` on a handle this loader handed out (or on
// `RTLD_DEFAULT`), so each address it answers is the dynamic linker's own definition of the name,
// and no handle is ever closed, so it stays live; `in_process` and `open` answer only handles
// `dlopen` returned.
unsafe impl Loader for DlLoader {
    #[inline]
    fn issuer(&self) -> Issuer {
        issuer()
    }

    #[inline]
    fn in_process(&self, soname: &CStr) -> Option<Library> {
        // SAFETY: `RTLD_NOLOAD` loads nothing, so no initialiser runs and no new symbol arrives:
        // the call only finds a library already in the link map.
        unsafe { Self::dlopen(soname, libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NOLOAD) }.ok()
    }
    #[inline]
    unsafe fn open(&self, soname: &CStr, flags: LoadFlags) -> Result<Library, LoadFailure> {
        // SAFETY: this fn's caller upholds `Loader::open`'s `# Safety`, which `dlopen`'s repeats.
        unsafe { Self::dlopen(soname, flags.bits()) }
    }
    #[inline]
    fn main_program(&self) -> Library {
        // SAFETY: the main program is loaded already, so nothing is loaded and no initialiser runs.
        library(unsafe { raw::dlopen(None, libc::RTLD_NOW) }.unwrap_or_else(|e| unreachable!("dlopen(NULL) answers the main program: {e}")))
    }
    #[inline]
    fn symbol(&self, lib: Library, name: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: `handle` refuses any token whose handle this loader's `dlopen` did not return;
        // a returned handle is never closed.
        unsafe { raw::dlsym(Some(handle(lib, "symbol")), name, None) }
    }
    #[inline]
    fn versioned_symbol(&self, lib: Library, name: &CStr, version: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: as `symbol`.
        unsafe { raw::dlsym(Some(handle(lib, "versioned_symbol")), name, Some(version)) }
    }
    #[inline]
    fn global_symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: the global scope needs no handle.
        unsafe { raw::dlsym(None, name, None) }
    }
    #[inline]
    fn global_versioned_symbol(&self, name: &CStr, version: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: as `global_symbol`.
        unsafe { raw::dlsym(None, name, Some(version)) }
    }
    fn object_of(&self, lib: Library) -> LoadedObject {
        // SAFETY: as `symbol`: a handle this loader's `dlopen` returned, never closed.
        let (dynamic, name) = unsafe { raw::link_map(handle(lib, "object_of")) }.unwrap_or_else(|| unreachable!("dlinfo(RTLD_DI_LINKMAP) answers a live handle"));
        token(dynamic, &name)
    }
    fn object_at(&self, addr: NonNull<c_void>) -> Option<LoadedObject> {
        raw::holding_object(addr).map(|(dynamic, name)| token(dynamic, &name))
    }
    fn is_undefined_at(&self, addr: NonNull<c_void>) -> bool {
        // Held to the end of the read; its drop (`dlclose`) ends what `addr` is known to mean.
        let Some(_held) = Pinned::at(addr) else { return false };
        // SAFETY: `_held` keeps the object holding `addr` loaded for the call.
        unsafe { raw::is_undefined_at(addr) }
    }
    fn file_of(&self, obj: LoadedObject) -> Option<PathBuf> {
        own(obj.issuer(), "file_of");
        obj.name().map(|name| PathBuf::from(OsStr::from_bytes(name.to_bytes())))
    }
    fn mapped_file_at(&self, addr: NonNull<c_void>) -> Option<PathBuf> {
        mapping_at(&fs::read("/proc/self/maps").ok()?, addr.as_ptr().addr())
    }
    fn symbol_at(&self, addr: NonNull<c_void>) -> Option<CString> {
        // Held until the name is copied; its drop (`dlclose`) ends what `addr` is known to mean.
        let _held = Pinned::at(addr)?;
        // SAFETY: `_held` keeps the object holding `addr` loaded for the call.
        unsafe { raw::symbol_at(addr) }
    }
    fn link_map(&self) -> Vec<LoadedObject> {
        raw::objects().iter().map(|(dynamic, name)| token(*dynamic, name)).collect()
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
        // a thread runs its first check would wait on it forever (WORLDPORTS.md, "`Host`'s state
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
