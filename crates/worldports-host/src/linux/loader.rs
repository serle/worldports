//! The C library's dynamic-linker calls `DlLoader` makes, one function each: `dlopen`,
//! `dlclose`, `dlinfo`, `dlsym`/`dlvsym`, `dladdr`/`dladdr1`, `dl_iterate_phdr`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{
    ffi::{CStr, c_int, c_void},
    mem::MaybeUninit,
    ptr::{self, NonNull},
    slice,
};
use std::{borrow::ToOwned, ffi::CString, string::String, vec::Vec};

/// The head of glibc's `struct link_map`: the fields every version keeps first.
#[repr(C)]
struct LinkMap {
    l_addr: usize,
    l_name: *const libc::c_char,
    l_ld: *const c_void,
}

/// `dladdr1`'s flag for the symbol entry.
const RTLD_DL_SYMENT: c_int = 1;

/// The calling thread's last dynamic-linker error, copied.
fn dl_error() -> String {
    // SAFETY: `dlerror` returns null or a NUL-terminated string valid until the next dl call.
    let e = unsafe { libc::dlerror() };
    if e.is_null() {
        return String::from("unknown dynamic-linker error");
    }
    // SAFETY: non-null, NUL-terminated, read before any other dl call on this thread.
    String::from(unsafe { CStr::from_ptr(e) }.to_string_lossy())
}

/// `dlopen(name, flags)`, `dlopen(NULL, flags)` for the main program: the handle, or the
/// linker's error text.
///
/// # Safety
///
/// Whatever `flags` lets the call load runs its initialisers and brings its symbols into the
/// process: the caller vouches for both, as `Loader::open`'s `# Safety` states. With
/// `RTLD_NOLOAD`, or for the main program, nothing is loaded.
pub(crate) unsafe fn dlopen(name: Option<&CStr>, flags: c_int) -> Result<NonNull<c_void>, String> {
    // SAFETY: `name` is null or NUL-terminated; what a load runs is the caller's (`# Safety`).
    let h = unsafe { libc::dlopen(name.map_or(ptr::null(), CStr::as_ptr), flags) };
    NonNull::new(h).ok_or_else(dl_error)
}

/// `dlclose(handle)`.
///
/// # Safety
///
/// `handle` is a handle `dlopen` returned whose reference the caller owns, given back once.
pub(crate) unsafe fn dlclose(handle: NonNull<c_void>) {
    // SAFETY: the caller's contract. Its error can only name a bad handle, which it rules out.
    unsafe { libc::dlclose(handle.as_ptr()) };
}

/// The identity (its dynamic section's address) and a copy of the name of the object `handle`
/// holds (`dlinfo(RTLD_DI_LINKMAP)`): `None` when the linker refuses.
///
/// # Safety
///
/// `handle` is a live handle `dlopen` returned, not yet closed.
pub(crate) unsafe fn link_map(handle: NonNull<c_void>) -> Option<(usize, CString)> {
    let mut map: *mut LinkMap = ptr::null_mut();
    // SAFETY: `handle` is live (the caller's contract); the call writes one `struct link_map *`.
    if unsafe { libc::dlinfo(handle.as_ptr(), libc::RTLD_DI_LINKMAP, (&raw mut map).cast()) } != 0 || map.is_null() {
        return None;
    }
    // SAFETY: `dlinfo` wrote the non-null link map of the object `handle` holds, live while it is.
    let head = unsafe { map.read() };
    // SAFETY: a link map's `l_name` is a NUL-terminated string (empty for the main program), live
    // while the object is; it is copied before this returns.
    let name = unsafe { CStr::from_ptr(head.l_name) }.to_owned();
    Some((head.l_ld.addr(), name))
}

/// `dlsym(handle, name)`, or `dlvsym` with `version`; `handle` `None` is the global scope
/// (`RTLD_DEFAULT`).
///
/// # Safety
///
/// `handle` is `None` or a live handle `dlopen` returned, not yet closed.
pub(crate) unsafe fn dlsym(handle: Option<NonNull<c_void>>, name: &CStr, version: Option<&CStr>) -> Option<NonNull<c_void>> {
    let h = handle.map_or(libc::RTLD_DEFAULT, NonNull::as_ptr);
    let sym = match version {
        // SAFETY: `h` is the global scope or a live handle (the caller's contract); `name` is
        // NUL-terminated.
        None => unsafe { libc::dlsym(h, name.as_ptr()) },
        // SAFETY: as above; `version` is NUL-terminated.
        Some(v) => unsafe { libc::dlvsym(h, name.as_ptr(), v.as_ptr()) },
    };
    NonNull::new(sym)
}

/// An entry's identity (its dynamic section's address) and a copy of its name, or `None` when
/// it has no dynamic section.
///
/// # Safety
///
/// `info` is an entry `dl_iterate_phdr` passed, live for the call.
unsafe fn identity(info: &libc::dl_phdr_info) -> Option<(usize, CString)> {
    if info.dlpi_phdr.is_null() {
        return None;
    }
    // SAFETY: `dlpi_phdr` points at the object's `dlpi_phnum` program headers, live for the call
    // (the caller's contract).
    let headers = unsafe { slice::from_raw_parts(info.dlpi_phdr, usize::from(info.dlpi_phnum)) };
    let base = usize::try_from(info.dlpi_addr).ok()?;
    let h = headers.iter().find(|h| h.p_type == libc::PT_DYNAMIC)?;
    let dynamic = usize::try_from(h.p_vaddr).ok().and_then(|v| base.checked_add(v))?;
    let name = if info.dlpi_name.is_null() {
        CString::default()
    } else {
        // SAFETY: a non-null `dlpi_name` is the object's NUL-terminated name, live for the call.
        unsafe { CStr::from_ptr(info.dlpi_name) }.to_owned()
    };
    Some((dynamic, name))
}

/// `dl_iterate_phdr`'s callback for [`objects`]: copies every entry's identity and name out.
unsafe extern "C" fn listing(info: *mut libc::dl_phdr_info, _size: usize, data: *mut c_void) -> c_int {
    // SAFETY: `data` is the `&mut Vec` `objects` passed, live and unaliased for the walk.
    let all = unsafe { &mut *data.cast::<Vec<(usize, CString)>>() };
    // SAFETY: `dl_iterate_phdr` passes a valid entry, live for the call.
    let info = unsafe { &*info };
    // SAFETY: as above: `info` is the walk's entry, live for the call.
    if let Some(found) = unsafe { identity(info) } {
        all.push(found);
    }
    0
}

/// Every loaded object with a dynamic section, in the link map's order (the main program
/// first): its dynamic section's address and a copy of its name, read while the loader holds
/// its lock (`dl_iterate_phdr`).
pub(crate) fn objects() -> Vec<(usize, CString)> {
    let mut all: Vec<(usize, CString)> = Vec::new();
    // SAFETY: `listing` is a callback of the type `dl_iterate_phdr` calls, and `all` outlives
    // the walk, which is the only user of the pointer.
    unsafe { libc::dl_iterate_phdr(Some(listing), (&raw mut all).cast()) };
    all
}

/// What [`holding`] looks for and what it finds: the object whose loaded segments hold `addr`,
/// as its dynamic section's address and a copy of its name.
struct Holding {
    addr: usize,
    found: Option<(usize, CString)>,
}

/// `dl_iterate_phdr`'s callback: stops at the object one of whose `PT_LOAD` segments holds
/// `data`'s address and copies its identity and name out. It runs while the loader holds the
/// lock `dlclose` takes to unlink an object, so the object and its name stay live meanwhile.
unsafe extern "C" fn holding(info: *mut libc::dl_phdr_info, _size: usize, data: *mut c_void) -> c_int {
    // SAFETY: `dl_iterate_phdr` passes a valid entry for the call.
    let info = unsafe { &*info };
    // SAFETY: `data` is the `&mut Holding` `holding_object` passed, live and unaliased for the walk.
    let want = unsafe { &mut *data.cast::<Holding>() };
    if info.dlpi_phdr.is_null() {
        return 0;
    }
    // SAFETY: `dlpi_phdr` points at the object's `dlpi_phnum` program headers, live for the call.
    let headers = unsafe { slice::from_raw_parts(info.dlpi_phdr, usize::from(info.dlpi_phnum)) };
    let Ok(base) = usize::try_from(info.dlpi_addr) else { return 0 };
    let at = |vaddr: u64| usize::try_from(vaddr).ok().and_then(|v| base.checked_add(v));
    let holds = headers.iter().any(|h| {
        let (Some(lo), Ok(len)) = (at(h.p_vaddr), usize::try_from(h.p_memsz)) else { return false };
        h.p_type == libc::PT_LOAD && (lo..lo.saturating_add(len)).contains(&want.addr)
    });
    if !holds {
        return 0;
    }
    // SAFETY: `info` is the entry `dl_iterate_phdr` passed, live for the call.
    let Some((dynamic, name)) = (unsafe { identity(info) }) else { return 0 };
    want.found = Some((dynamic, name));
    1
}

/// The dynamic-section address and a copy of the name of the loaded object whose segments hold
/// `addr`, read while the loader holds its lock (`dl_iterate_phdr`).
pub(crate) fn holding_object(addr: NonNull<c_void>) -> Option<(usize, CString)> {
    let mut want = Holding {
        addr: addr.as_ptr().addr(),
        found: None,
    };
    // SAFETY: `holding` is a callback of the type `dl_iterate_phdr` calls, and `want` outlives
    // the walk, which is the only user of the pointer.
    unsafe { libc::dl_iterate_phdr(Some(holding), (&raw mut want).cast()) };
    want.found
}

/// A copy of the name of the symbol whose definition holds `addr` (`dladdr`'s `dli_sname`).
///
/// # Safety
///
/// The object holding `addr` stays loaded for the call: the caller holds a reference on it.
pub(crate) unsafe fn symbol_at(addr: NonNull<c_void>) -> Option<CString> {
    let mut info = MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: `info` is writable; `addr` is only compared against mappings.
    if unsafe { libc::dladdr(addr.as_ptr(), info.as_mut_ptr()) } == 0 {
        return None;
    }
    // SAFETY: `dladdr` returned non-zero, so it filled `info`.
    let s = unsafe { info.assume_init() }.dli_sname;
    // SAFETY: a non-null `dli_sname` is the symbol's NUL-terminated name, in the object the caller
    // keeps loaded, copied before this returns.
    (!s.is_null()).then(|| unsafe { CStr::from_ptr(s) }.to_owned())
}

/// Whether the symbol entry `dladdr1` finds for `addr` is undefined (`st_shndx == SHN_UNDEF`).
///
/// # Safety
///
/// As [`symbol_at`]: the object holding `addr` stays loaded for the call.
pub(crate) unsafe fn is_undefined_at(addr: NonNull<c_void>) -> bool {
    let mut info = MaybeUninit::<libc::Dl_info>::uninit();
    let mut entry: *mut c_void = ptr::null_mut();
    // SAFETY: `info` and `entry` are writable; `addr` is only compared against mappings.
    let r = unsafe { libc::dladdr1(addr.as_ptr(), info.as_mut_ptr(), &raw mut entry, RTLD_DL_SYMENT) };
    // SAFETY: a non-null `RTLD_DL_SYMENT` answer points at the `Elf64_Sym` of the object holding
    // `addr`, which the caller keeps loaded.
    r != 0 && !entry.is_null() && unsafe { (*entry.cast::<libc::Elf64_Sym>()).st_shndx } == 0
}
