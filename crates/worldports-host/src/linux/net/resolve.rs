//! Name lookups through glibc's asynchronous resolver (`getaddrinfo_a(3)`): one heap block per
//! lookup with two owners, the caller and glibc's completion notification, so a lookup abandoned
//! at its deadline is freed by whichever lets go last.

use core::{
    ffi::{CStr, c_char, c_int, c_void},
    fmt, mem,
    ptr::{self, NonNull},
    slice,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::Duration,
};
use std::{
    boxed::Box,
    ffi::CString,
    io,
    net::SocketAddr,
    sync::{Mutex, PoisonError},
    vec::Vec,
};

use super::RawAddr;
use worldports::NetAddr;

/// glibc's `struct gaicb`.
#[repr(C)]
struct Gaicb {
    ar_name: *const c_char,
    ar_service: *const c_char,
    ar_request: *const libc::addrinfo,
    ar_result: *mut libc::addrinfo,
    ret: c_int,
    reserved: [c_int; 5],
}

/// glibc's `struct sigevent` with its `SIGEV_THREAD` member: 64 bytes on 64-bit targets.
#[repr(C)]
struct SigEvent {
    value: libc::sigval,
    signo: c_int,
    notify: c_int,
    function: Option<extern "C" fn(libc::sigval)>,
    attributes: *mut libc::pthread_attr_t,
    pad: [c_int; 8],
}

const _: () = assert!(size_of::<SigEvent>() == 64, "glibc's `sigevent` is 64 bytes");

/// `getaddrinfo_a`'s mode that returns at once.
const GAI_NOWAIT: c_int = 1;
/// The lookup is still running.
const EAI_INPROGRESS: c_int = -100;
/// `gai_cancel`: the lookup was cancelled, and no notification will come.
const EAI_CANCELED: c_int = -101;
/// glibc's `EAI_ADDRFAMILY`: the host has no address of the family asked.
const EAI_ADDRFAMILY: c_int = -9;
/// `gai_suspend`: a signal interrupted the wait.
const EAI_INTR: c_int = -104;

unsafe extern "C" {
    fn getaddrinfo_a(mode: c_int, list: *mut *mut Gaicb, nitems: c_int, sevp: *mut SigEvent) -> c_int;
    fn gai_suspend(list: *const *const Gaicb, nitems: c_int, timeout: *const libc::timespec) -> c_int;
    fn gai_error(req: *mut Gaicb) -> c_int;
    fn gai_cancel(req: *mut Gaicb) -> c_int;
}

/// One name lookup: everything glibc's resolver thread reads or writes after the call that
/// started it has returned, in one heap block that the caller and the completion notification
/// each own a share of.
///
/// Only `LibcNet` makes one; a [`Kernel`](crate::Kernel) receives it to start, wait for or
/// cancel the lookup. A simulator models a lookup at `Net::resolve_by`, from the host and port;
/// a kernel that answers `getaddrinfo_a` without starting the lookup leaves its block held for
/// good, counted in `NetStats::resolve_leaks`.
pub struct NameLookup {
    cb: Gaicb,
    host: CString,
    service: CString,
    hints: libc::addrinfo,
    /// The shares still held: the caller's and the notification's.
    owners: AtomicU32,
    /// Whether the lookup was handed to glibc: a second start is refused.
    started: AtomicBool,
}

// SAFETY: the raw pointers are into the block itself (the strings and hints) or the result glibc
// writes before it notifies; the block is shared across threads only through the owner count.
unsafe impl Send for NameLookup {}
// SAFETY: as above: `&NameLookup` exposes only the host, the port and atomics.
unsafe impl Sync for NameLookup {}

impl fmt::Debug for NameLookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NameLookup({:?}, {})", self.host, self.port())
    }
}

/// The lookups whose caller has let go while their notification has not run: a notification that
/// never runs (glibc could not start its thread) leaves its lookup here for good.
static LET_GO: Mutex<Vec<Lookup>> = Mutex::new(Vec::new());

/// A pointer to a live [`NameLookup`], as the let-go list keeps it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Lookup(NonNull<NameLookup>);

// SAFETY: a `Lookup` is only compared, or dereferenced under `LET_GO`'s lock while its block
// holds a share.
unsafe impl Send for Lookup {}

impl NameLookup {
    /// Returns a lookup of `host`, its answers each with `port`, held by two owners.
    ///
    /// # Errors
    /// `InvalidInput` for a host name with a NUL byte.
    pub(crate) fn new(host: &str, port: u16) -> io::Result<NonNull<Self>> {
        let host = CString::new(host).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a host name with a NUL byte"))?;
        let service = CString::new(port.to_string()).expect("invariant: a number has no NUL");
        // SAFETY: an all-zero `addrinfo` is valid: integers and null pointers.
        let mut hints: libc::addrinfo = unsafe { mem::zeroed() };
        hints.ai_flags = libc::AI_ADDRCONFIG | libc::AI_NUMERICSERV;
        hints.ai_socktype = libc::SOCK_STREAM;
        let block = Box::new(Self {
            cb: Gaicb {
                ar_name: ptr::null(),
                ar_service: ptr::null(),
                ar_request: ptr::null(),
                ar_result: ptr::null_mut(),
                ret: 0,
                reserved: [0; 5],
            },
            host,
            service,
            hints,
            owners: AtomicU32::new(2),
            started: AtomicBool::new(false),
        });
        let mut block = NonNull::from(Box::leak(block));
        // SAFETY: `block` is the box just leaked, not yet shared.
        let me = unsafe { block.as_mut() };
        me.cb.ar_name = me.host.as_ptr();
        me.cb.ar_service = me.service.as_ptr();
        me.cb.ar_request = &raw const me.hints;
        Ok(block)
    }

    /// Returns the name looked up.
    #[must_use]
    pub fn host(&self) -> &CStr {
        &self.host
    }

    /// Returns the port each answer carries.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.service.to_str().ok().and_then(|s| s.parse().ok()).unwrap_or(0)
    }

    /// The request as glibc names it.
    fn cb(&self) -> *mut Gaicb {
        (&raw const self.cb).cast_mut()
    }

    /// The lookup's status: 0 done, `EAI_INPROGRESS` running, or the error it ended with.
    fn status(&self) -> c_int {
        // SAFETY: `cb` is a live request this block holds; `gai_error` reads its status.
        unsafe { gai_error(self.cb()) }
    }

    /// The addresses glibc answered, in its order, once the lookup is done.
    pub(crate) fn answers(&self) -> io::Result<Vec<SocketAddr>> {
        match self.status() {
            0 => {}
            e => return Err(gai(e)),
        }
        let mut out = Vec::new();
        let mut at = self.cb.ar_result;
        while let Some(ai) = NonNull::new(at) {
            // SAFETY: glibc wrote the list before the lookup was done, and it stays until the
            // last owner frees it; each node is a live `addrinfo`.
            let ai = unsafe { ai.as_ref() };
            if let Some(addr) = NonNull::new(ai.ai_addr) {
                let len = usize::try_from(ai.ai_addrlen).unwrap_or(0);
                // SAFETY: `ai_addr` points at `ai_addrlen` readable bytes of an address.
                let bytes = unsafe { slice::from_raw_parts(addr.as_ptr().cast::<u8>(), len) };
                if let NetAddr::Ip(a) = RawAddr::from_bytes(bytes).to_addr() {
                    out.push(a);
                }
            }
            at = ai.ai_next;
        }
        Ok(out)
    }

    /// Hands the lookup to glibc, which notifies the block's second owner when it is done.
    pub(crate) fn start(&self) -> io::Result<()> {
        if self.started.swap(true, Ordering::AcqRel) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a lookup is started once"));
        }
        let mut sig = SigEvent {
            value: libc::sigval {
                sival_ptr: ptr::from_ref(self).cast_mut().cast::<c_void>(),
            },
            signo: 0,
            notify: libc::SIGEV_THREAD,
            function: Some(notified),
            attributes: ptr::null_mut(),
            pad: [0; 8],
        };
        let mut list = [self.cb()];
        // SAFETY: `list` names this block's request, which lives until its last owner lets go;
        // glibc copies `sig`.
        match unsafe { getaddrinfo_a(GAI_NOWAIT, list.as_mut_ptr(), 1, &raw mut sig) } {
            0 => Ok(()),
            e => Err(gai(e)),
        }
    }

    /// Waits up to `timeout` for the lookup: `true` once it is done, `false` at the timeout or
    /// when a signal interrupted the wait.
    pub(crate) fn suspend(&self, timeout: Duration) -> io::Result<bool> {
        let t = libc::timespec {
            tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
            tv_nsec: libc::c_long::from(timeout.subsec_nanos()),
        };
        let list = [self.cb().cast_const()];
        // SAFETY: `list` names this block's request; `t` is a live timespec.
        match unsafe { gai_suspend(list.as_ptr(), 1, &raw const t) } {
            0 => Ok(true),
            libc::EAI_AGAIN | EAI_INTR => Ok(false),
            e => Err(gai(e)),
        }
    }

    /// Cancels the lookup: `true` when glibc cancelled it, so no notification will come.
    pub(crate) fn cancel(&self) -> bool {
        // SAFETY: `cb` is this block's request.
        unsafe { gai_cancel(self.cb()) == EAI_CANCELED }
    }
}

/// The notification glibc's thread runs when a lookup is done: drops the notification's share.
extern "C" fn notified(value: libc::sigval) {
    if let Some(block) = NonNull::new(value.sival_ptr.cast::<NameLookup>()) {
        // SAFETY: the value is the block `start` handed glibc, alive while this share is held.
        unsafe { release(block) };
    }
}

/// Drops one share of `block`, freeing it and glibc's result when it is the last.
///
/// # Safety
/// `block` is a live lookup, and the caller holds the share it drops.
pub(crate) unsafe fn release(block: NonNull<NameLookup>) {
    let mut let_go = LET_GO.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the caller's share keeps `block` alive.
    if unsafe { block.as_ref() }.owners.fetch_sub(1, Ordering::AcqRel) == 1 {
        let_go.retain(|l| l.0 != block);
        drop(let_go);
        // SAFETY: this was the last share: nothing else reaches the block, which `new` leaked.
        let block = unsafe { Box::from_raw(block.as_ptr()) };
        if !block.cb.ar_result.is_null() {
            // SAFETY: glibc's result list, freed once, by the last owner.
            unsafe { libc::freeaddrinfo(block.cb.ar_result) };
        }
    }
}

/// The caller lets go of `block`: it joins the let-go list until its notification runs.
///
/// # Safety
/// As [`release`]: `block` is live and the caller holds its share.
pub(crate) unsafe fn let_go(block: NonNull<NameLookup>) {
    LET_GO.lock().unwrap_or_else(PoisonError::into_inner).push(Lookup(block));
    // SAFETY: the caller's contract, passed on.
    unsafe { release(block) };
}

/// The lookups the caller let go that glibc reports done while their notification has not run.
pub(crate) fn leaks() -> u64 {
    let let_go = LET_GO.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: a listed block holds its notification's share, and leaves the list under this lock
    // before it is freed.
    let done = let_go.iter().filter(|l| unsafe { l.0.as_ref() }.status() != EAI_INPROGRESS).count();
    u64::try_from(done).unwrap_or(u64::MAX)
}

/// A resolver error as an `io::Error`: an unknown name is `NotFound`.
fn gai(code: c_int) -> io::Error {
    match code {
        libc::EAI_NONAME | libc::EAI_NODATA | EAI_ADDRFAMILY => io::Error::new(io::ErrorKind::NotFound, "no such host"),
        libc::EAI_MEMORY => io::Error::from(io::ErrorKind::OutOfMemory),
        libc::EAI_SYSTEM => io::Error::last_os_error(),
        libc::EAI_AGAIN => io::Error::other("temporary failure in name resolution"),
        e => {
            // SAFETY: takes no pointer; answers a static string for any code.
            let text = unsafe { libc::gai_strerror(e) };
            // SAFETY: `text` is glibc's static, NUL-terminated message.
            io::Error::other(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
        }
    }
}
