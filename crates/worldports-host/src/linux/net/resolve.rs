//! Name lookups through glibc's asynchronous resolver (`getaddrinfo_a(3)` with no notification):
//! one heap block per lookup, freed by the call that made it once glibc is done with it, or, for
//! a lookup abandoned at its deadline, by a later call that finds it done.

use core::{
    cell::UnsafeCell,
    ffi::{CStr, c_char, c_int},
    fmt, mem,
    ptr::{self, NonNull},
    slice,
    sync::atomic::{AtomicBool, AtomicI32, Ordering},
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
use crate::linux::os::getpid;
use worldports::{Forked, NetAddr};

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

/// `getaddrinfo_a`'s mode that returns at once.
const GAI_NOWAIT: c_int = 1;
/// The lookup is still running.
const EAI_INPROGRESS: c_int = -100;
/// `gai_cancel`'s answer for a lookup it removed from glibc's queue.
const EAI_CANCELED: c_int = -101;
/// `gai_cancel`'s answer for a lookup no longer in glibc's queue: done, and dequeued.
const EAI_ALLDONE: c_int = -103;
/// glibc's `EAI_ADDRFAMILY`: the host has no address of the family asked.
const EAI_ADDRFAMILY: c_int = -9;

unsafe extern "C" {
    fn getaddrinfo_a(mode: c_int, list: *mut *mut Gaicb, nitems: c_int, sevp: *mut libc::sigevent) -> c_int;
    fn gai_suspend(list: *const *const Gaicb, nitems: c_int, timeout: *const libc::timespec) -> c_int;
    fn gai_error(req: *mut Gaicb) -> c_int;
    fn gai_cancel(req: *mut Gaicb) -> c_int;
}

/// One name lookup: everything glibc's resolver thread reads or writes after the call that
/// started it has returned, in one heap block.
///
/// Only `LibcNet` makes one; a [`Kernel`](crate::Kernel) receives it to start, wait for or
/// cancel the lookup. A simulator models a lookup at `Net::resolve_by` and
/// `Net::resolve_start`, from the host and port.
/// The block is freed once glibc's own status for it (`gai_error`) says it is no longer running
/// and `gai_cancel` answers that it is dequeued (`EAI_ALLDONE`), or once `gai_cancel` answers
/// that it cancelled it (the `Kernel`'s **Lookups** promise). No
/// other answer is trusted with its memory: a lookup whose start answered `Err` is held until its
/// status ends, for good if it never started, counted in `NetStats::resolve_leaks`.
pub struct NameLookup {
    /// glibc writes `ar_result` and the status while a shared reference to the block is held.
    cb: UnsafeCell<Gaicb>,
    host: CString,
    service: CString,
    hints: libc::addrinfo,
    /// Whether the lookup was handed to glibc: a second start is refused.
    started: AtomicBool,
}

// SAFETY: the raw pointers are into the block itself (the strings and hints) or the result glibc
// writes before it reports the lookup done; glibc's writes go through the `UnsafeCell`.
unsafe impl Send for NameLookup {}
// SAFETY: as above: `&NameLookup` exposes only the host, the port, the status and an atomic.
unsafe impl Sync for NameLookup {}

impl fmt::Debug for NameLookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NameLookup({:?}, {})", self.host, self.port())
    }
}

/// The lookups abandoned at their deadline that glibc may still be running: each is freed by a
/// later lookup or `stats` that finds it done.
static LET_GO: Mutex<Vec<Lookup>> = Mutex::new(Vec::new());

/// The process that started the first lookup, 0 before one. A forked child of it (whose ID
/// differs) starts none: glibc's resolver lock may be held in it for good, and so may `LET_GO`.
/// A process ID, not a fork guard in a `OnceLock`: a fork while another thread initialised the
/// cell would leave the child's cell initialising for good, and its first lookup waiting on it.
static STARTER: AtomicI32 = AtomicI32::new(0);

/// A pointer to a live [`NameLookup`] the let-go list owns.
struct Lookup(NonNull<NameLookup>);

// SAFETY: a `Lookup` is the only owner of its block, reached only under `LET_GO`'s lock.
unsafe impl Send for Lookup {}

impl NameLookup {
    /// Returns a lookup of `host`, its answers each with `port`, owned by the caller until it is
    /// freed or let go.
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
            cb: UnsafeCell::new(Gaicb {
                ar_name: ptr::null(),
                ar_service: ptr::null(),
                ar_request: ptr::null(),
                ar_result: ptr::null_mut(),
                // Running until glibc says otherwise: a block glibc never took is never freed.
                ret: EAI_INPROGRESS,
                reserved: [0; 5],
            }),
            host,
            service,
            hints,
            started: AtomicBool::new(false),
        });
        let mut block = NonNull::from(Box::leak(block));
        // SAFETY: `block` is the box just leaked, not yet shared.
        let me = unsafe { block.as_mut() };
        let cb = me.cb.get_mut();
        cb.ar_name = me.host.as_ptr();
        cb.ar_service = me.service.as_ptr();
        cb.ar_request = &raw const me.hints;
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
    const fn cb(&self) -> *mut Gaicb {
        self.cb.get()
    }

    /// The lookup's status, glibc's own: 0 done, `EAI_INPROGRESS` running, or the error it ended
    /// with.
    pub(crate) fn status(&self) -> c_int {
        // SAFETY: `cb` is a live request this block holds; `gai_error` reads its status.
        unsafe { gai_error(self.cb()) }
    }

    /// Whether glibc is still running the lookup, or may still be writing it: a status that is
    /// no longer running is trusted only once `gai_cancel` answers `EAI_ALLDONE`. glibc stores the
    /// result, then the status, with no barrier between them, and takes its mutex only to
    /// dequeue the request; `gai_cancel` answers under that mutex, after the dequeue, so its
    /// answer orders every store of the lookup's before the reads that follow, on a weak memory
    /// model as on x86.
    pub(crate) fn running(&self) -> bool {
        // SAFETY: `cb` is this block's request; a done request is not in glibc's queue, so
        // `gai_cancel` finds nothing to cancel and only answers.
        self.status() == EAI_INPROGRESS || unsafe { gai_cancel(self.cb()) } != EAI_ALLDONE
    }

    /// The addresses glibc answered, in its order, once the lookup is done.
    pub(crate) fn answers(&self) -> io::Result<Vec<SocketAddr>> {
        if self.running() {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "the lookup is still running"));
        }
        match self.status() {
            0 => {}
            e => return Err(gai(e, Errno::Elsewhere)),
        }
        let mut out = Vec::new();
        // SAFETY: the lookup is done, so glibc writes the request no more.
        let mut at = unsafe { (*self.cb()).ar_result };
        while let Some(ai) = NonNull::new(at) {
            // SAFETY: glibc wrote the list before the lookup was done, and it stays until the
            // block is freed; each node is a live `addrinfo`.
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

    /// Hands the lookup to glibc, with no notification: its end is learnt from its status.
    pub(crate) fn start(&self) -> io::Result<()> {
        if self.started.swap(true, Ordering::AcqRel) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a lookup is started once"));
        }
        let mut list = [self.cb()];
        // SAFETY: `list` names this block's request, which lives until glibc reports it no longer
        // running; with no `sigevent`, glibc notifies nothing and keeps no pointer of ours but
        // the request's.
        match unsafe { getaddrinfo_a(GAI_NOWAIT, list.as_mut_ptr(), 1, ptr::null_mut()) } {
            0 => Ok(()),
            e => Err(gai(e, Errno::Here)),
        }
    }

    /// Waits up to `timeout` for the lookup to end. Its answer says nothing the status does not:
    /// glibc answers a timeout as `EAI_SYSTEM` and a lookup already done as `EAI_ALLDONE`, so the
    /// caller reads the status after it, whatever it answered.
    pub(crate) fn suspend(&self, timeout: Duration) {
        let t = libc::timespec {
            tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
            tv_nsec: libc::c_long::from(timeout.subsec_nanos()),
        };
        let list = [self.cb().cast_const()];
        // SAFETY: `list` names this block's request; `t` is a live timespec.
        let _ = unsafe { gai_suspend(list.as_ptr(), 1, &raw const t) };
    }

    /// Asks glibc to cancel the lookup: `true` when it did, so glibc holds no pointer into the
    /// block. glibc leaves a cancelled lookup's status as running, so only this answer says so.
    pub(crate) fn cancel(&self) -> bool {
        // SAFETY: `cb` is this block's request.
        unsafe { gai_cancel(self.cb()) == EAI_CANCELED }
    }
}

/// Answers whether this process may start a lookup, marking it the starter on its first:
/// [`Forked`] in a forked child of the starter.
pub(crate) fn may_start() -> io::Result<()> {
    let me = getpid();
    match STARTER.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(()),
        Err(starter) if starter == me => Ok(()),
        Err(_) => Err(io::Error::other(Forked)),
    }
}

/// Frees `block`, and glibc's result in it.
///
/// # Safety
/// `block` is a lookup `NameLookup::new` made, glibc no longer runs it, and the caller is its
/// only owner, holding no reference into it.
pub(crate) unsafe fn free(block: NonNull<NameLookup>) {
    // SAFETY: the caller's contract: the only owner, and `new` leaked the box.
    let block = unsafe { Box::from_raw(block.as_ptr()) };
    let result = block.cb.into_inner().ar_result;
    if !result.is_null() {
        // SAFETY: glibc's result list, freed once, by the block's only owner.
        unsafe { libc::freeaddrinfo(result) };
    }
}

/// Puts `block` on the let-go list, which frees it once glibc no longer runs it, and frees every
/// listed lookup glibc has finished.
///
/// # Safety
/// `block` is a lookup `NameLookup::new` made, and the caller is its only owner, holding no
/// reference into it.
pub(crate) unsafe fn let_go(block: NonNull<NameLookup>) {
    let mut list = LET_GO.lock().unwrap_or_else(PoisonError::into_inner);
    list.push(Lookup(block));
    reap(&mut list, |l| l.running());
}

/// Frees each listed lookup `running` says glibc no longer runs.
fn reap(list: &mut Vec<Lookup>, running: impl Fn(&NameLookup) -> bool) {
    list.retain(|l| {
        // SAFETY: a listed block is live, owned by the list.
        if running(unsafe { l.0.as_ref() }) {
            return true;
        }
        // SAFETY: glibc no longer runs it, and the list was its only owner; it leaves the list.
        unsafe { free(l.0) };
        false
    });
}

/// Frees every abandoned lookup glibc has finished, and counts those it still runs: none in a
/// forked child of the starter, which touches neither the list nor glibc.
pub(crate) fn leaks() -> u64 {
    let starter = STARTER.load(Ordering::Acquire);
    if starter == 0 || starter != getpid() {
        return 0;
    }
    let mut list = LET_GO.lock().unwrap_or_else(PoisonError::into_inner);
    reap(&mut list, NameLookup::running);
    u64::try_from(list.len()).unwrap_or(u64::MAX)
}

/// Whose `errno` an `EAI_SYSTEM` goes with.
#[derive(Clone, Copy)]
enum Errno {
    /// The calling thread's: the call that answered it ran here.
    Here,
    /// glibc's resolver thread's, which this thread cannot read.
    Elsewhere,
}

/// A resolver error as an `io::Error`: an unknown name is `NotFound`.
fn gai(code: c_int, errno: Errno) -> io::Error {
    match code {
        libc::EAI_NONAME | libc::EAI_NODATA | EAI_ADDRFAMILY => io::Error::new(io::ErrorKind::NotFound, "no such host"),
        libc::EAI_MEMORY => io::Error::from(io::ErrorKind::OutOfMemory),
        libc::EAI_SYSTEM => match errno {
            Errno::Here => io::Error::last_os_error(),
            Errno::Elsewhere => io::Error::other("the system resolver failed"),
        },
        libc::EAI_AGAIN => io::Error::other("temporary failure in name resolution"),
        e => {
            // SAFETY: takes no pointer; answers a static string for any code.
            let text = unsafe { libc::gai_strerror(e) };
            // SAFETY: `text` is glibc's static, NUL-terminated message.
            io::Error::other(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::{Lookup, NameLookup, reap};

    /// A listed lookup is freed once glibc no longer runs it (done, failed or cancelled), and kept
    /// while it does.
    #[test]
    fn the_reaper_frees_only_what_glibc_has_finished() {
        let mut list: Vec<Lookup> = ["spx.example", "ndx.example"]
            .into_iter()
            .map(|h| Lookup(NameLookup::new(h, 443).expect("a name with no NUL")))
            .collect();
        reap(&mut list, |l| l.host().to_bytes() == b"spx.example");
        assert_eq!(list.len(), 1, "the cancelled lookup is freed, the running one kept");
        reap(&mut list, |_| false);
        assert!(list.is_empty());
    }
}
