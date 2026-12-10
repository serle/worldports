//! Signals: `sigaction(2)`, `sigaltstack(2)`, `pthread_sigmask(3)`, `killpg(3)`, `tgkill(2)`, a
//! thread's mask blocked for a scope, the wipe-on-fork page the signal table's guard lives on, and
//! the one write a handler makes.

use core::{
    ffi::{c_int, c_long, c_void},
    mem::{self, MaybeUninit},
    ptr::{self, NonNull},
    sync::atomic::AtomicU32,
};
use std::io;

use super::os::check;
use worldports::{AltStack, MaskHow, SigAction, SigActionFlags, SigHandler, Signal, SignalSet};

/// The kernel's `sigset_t` of `set`. Signals 32 and 33, which the C library keeps, are left out
/// (`sigaddset` refuses them).
fn sigset_of(set: SignalSet) -> libc::sigset_t {
    let mut s = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: `s` is live and writable; the call fills it.
    unsafe { libc::sigemptyset(s.as_mut_ptr()) };
    // SAFETY: filled by `sigemptyset` above.
    let mut s = unsafe { s.assume_init() };
    for sig in set.iter() {
        // SAFETY: `s` is a live set; a number the C library keeps answers -1 and changes nothing.
        unsafe { libc::sigaddset(&raw mut s, sig.raw()) };
    }
    s
}

/// The signals 1 to 64 that `s` holds.
fn set_of(s: &libc::sigset_t) -> SignalSet {
    // SAFETY: `s` is a live, initialised set, and every number asked is in 1..=64.
    (1..=64).filter(|&n| unsafe { libc::sigismember(s, n) } == 1).map(Signal::from_raw).collect()
}

/// The C library's `struct sigaction` of `action`.
fn raw_action(action: SigAction) -> libc::sigaction {
    // SAFETY: an all-zero `sigaction` is a valid value of the C type: `SIG_DFL`, no flags.
    let mut a: libc::sigaction = unsafe { mem::zeroed() };
    let (handler, siginfo) = match action.handler {
        SigHandler::Default => (libc::SIG_DFL, 0),
        SigHandler::Ignore => (libc::SIG_IGN, 0),
        SigHandler::Handler(f) => (f as usize, 0),
        SigHandler::Action(f) => (f as usize, libc::SA_SIGINFO),
    };
    a.sa_sigaction = handler;
    a.sa_mask = sigset_of(action.mask);
    a.sa_flags = action.flags.bits().cast_signed() | siginfo;
    a
}

/// The action the C library's `struct sigaction` holds.
fn action_of(a: &libc::sigaction) -> SigAction {
    let handler = match a.sa_sigaction {
        libc::SIG_DFL => SigHandler::Default,
        libc::SIG_IGN => SigHandler::Ignore,
        f if a.sa_flags & libc::SA_SIGINFO != 0 => {
            // SAFETY: the kernel answered an installed handler, which `sigaction` took as an
            // `sa_sigaction` (`SA_SIGINFO`): a non-null address of a function of this type.
            SigHandler::Action(unsafe { mem::transmute::<usize, extern "C" fn(i32, *mut c_void, *mut c_void)>(f) })
        }
        // SAFETY: as above, an installed `sa_handler`, a non-null function address.
        f => SigHandler::Handler(unsafe { mem::transmute::<usize, extern "C" fn(i32)>(f) }),
    };
    SigAction {
        handler,
        mask: set_of(&a.sa_mask),
        flags: SigActionFlags::from_bits_truncate(a.sa_flags.cast_unsigned()),
    }
}

/// `sigaction(2)` of `sig`: installs `action` if given, and answers the action before.
///
/// # Safety
///
/// As [`Signals::sigaction`](worldports::Signals::sigaction): an installed handler is sound to
/// run at any instruction, for as long as it is installed.
pub(crate) unsafe fn sigaction(sig: Signal, action: Option<SigAction>) -> io::Result<SigAction> {
    let new = action.map(raw_action);
    let mut old = MaybeUninit::<libc::sigaction>::uninit();
    let new_ptr = new.as_ref().map_or(ptr::null(), ptr::from_ref);
    // SAFETY: `new_ptr` is null or a live action, whose handler the caller vouches for; `old`
    // is live and writable.
    check(unsafe { libc::sigaction(sig.raw(), new_ptr, old.as_mut_ptr()) })?;
    // SAFETY: a successful `sigaction` filled `old`.
    Ok(action_of(unsafe { old.assume_init_ref() }))
}

/// `sigaltstack(2)`: the calling thread's alternate stack set to `stack`, or disabled.
///
/// # Safety
///
/// As [`Signals::sigaltstack`](worldports::Signals::sigaltstack): the stack stays live, and is
/// used for nothing else, while it is installed.
pub(crate) unsafe fn sigaltstack(stack: Option<AltStack<'_>>) -> io::Result<()> {
    let ss = match stack {
        Some(mut s) => {
            let run = s.as_mut_slice();
            libc::stack_t {
                ss_sp: run.as_mut_ptr().cast(),
                ss_flags: 0,
                ss_size: run.len(),
            }
        }
        None => libc::stack_t {
            ss_sp: ptr::null_mut(),
            ss_flags: libc::SS_DISABLE,
            ss_size: 0,
        },
    };
    // SAFETY: `ss` is live; the stack it names stays live while installed (this fn's
    // `# Safety`); no old stack is asked for.
    check(unsafe { libc::sigaltstack(&raw const ss, ptr::null_mut()) }).map(drop)
}

/// `pthread_sigmask(3)` of the calling thread: `set` applied as `how` says, the mask before
/// answered. The C library never blocks the two signals it keeps, and answers an error number
/// rather than setting `errno`.
pub(crate) fn pthread_sigmask(how: MaskHow, set: SignalSet) -> io::Result<SignalSet> {
    let how = match how {
        MaskHow::Block => libc::SIG_BLOCK,
        MaskHow::Unblock => libc::SIG_UNBLOCK,
        MaskHow::Set => libc::SIG_SETMASK,
    };
    let new = sigset_of(set);
    let mut old = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: `new` is a live set; `old` is live and writable.
    let err = unsafe { libc::pthread_sigmask(how, &raw const new, old.as_mut_ptr()) };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err));
    }
    // SAFETY: a successful call filled `old`.
    Ok(set_of(unsafe { old.assume_init_ref() }))
}

/// `killpg(3)`: `kill(2)` of the negated group.
pub(crate) fn killpg(pgid: c_int, sig: Signal) -> io::Result<()> {
    // SAFETY: no pointer argument.
    check(unsafe { libc::killpg(pgid, sig.raw()) }).map(drop)
}

/// `tgkill(2)` of thread `tid` in thread group `tgid`.
pub(crate) fn tgkill(tgid: c_int, tid: c_int, sig: Signal) -> io::Result<()> {
    // SAFETY: no pointer argument.
    let r = unsafe { libc::syscall(libc::SYS_tgkill, tgid, tid, sig.raw()) };
    check(c_int::try_from(r).unwrap_or(-1)).map(drop)
}

/// The calling thread's signal mask, every signal blocked until dropped, then restored: by raw
/// `rt_sigprocmask`, so glibc's two internal signals (32 and 33, which its `sigfillset` and
/// `pthread_sigmask` leave out) are blocked too, as glibc's own spawn blocks them.
pub(crate) struct Blocked(u64);

impl Blocked {
    /// Blocks every signal in the calling thread.
    pub(crate) fn all() -> io::Result<Self> {
        let all = u64::MAX;
        let mut old = 0u64;
        // SAFETY: `all` and `old` are live kernel signal sets (8 bytes), `old` writable.
        let r = unsafe { libc::syscall(libc::SYS_rt_sigprocmask, c_long::from(libc::SIG_SETMASK), &raw const all, &raw mut old, 8usize) };
        if r == 0 { Ok(Self(old)) } else { Err(io::Error::last_os_error()) }
    }
}

impl Drop for Blocked {
    fn drop(&mut self) {
        // SAFETY: the saved set is a live kernel signal set (8 bytes); no old mask is asked for.
        unsafe {
            libc::syscall(libc::SYS_rt_sigprocmask, c_long::from(libc::SIG_SETMASK), &raw const self.0, ptr::null_mut::<u64>(), 8usize);
        }
    }
}

/// Maps one private anonymous page the kernel zeroes in every forked child (`MADV_WIPEONFORK`),
/// never unmapped, and answers its first word.
#[cfg(not(miri))]
pub(crate) fn wipe_on_fork_word() -> io::Result<&'static AtomicU32> {
    let len = super::os::page_size();
    // SAFETY: a new private anonymous mapping at an address the kernel picks: it overlaps nothing.
    let addr = unsafe { libc::mmap(ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
    if addr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `addr` is the page just mapped, owned here alone.
    if let Err(e) = check(unsafe { libc::madvise(addr, len, libc::MADV_WIPEONFORK) }) {
        // SAFETY: the page just mapped, never handed out.
        unsafe { libc::munmap(addr, len) };
        return Err(e);
    }
    let word = NonNull::new(addr.cast::<AtomicU32>()).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM))?;
    // SAFETY: a page-aligned, zeroed, writable page, never unmapped, holds a valid `AtomicU32`
    // at its start for the rest of the process.
    Ok(unsafe { word.as_ref() })
}

/// The word, under Miri (which has no `madvise`): a leaked heap word no fork can wipe.
#[cfg(miri)]
pub(crate) fn wipe_on_fork_word() -> io::Result<&'static AtomicU32> {
    Ok(std::boxed::Box::leak(std::boxed::Box::new(AtomicU32::new(0))))
}

/// Adds one to the eventfd `fd` from a signal handler: one `write(2)`, async-signal-safe. A full
/// count or a closed number answers an error nobody can be told of, so it is dropped.
pub(crate) fn ring(fd: c_int) {
    let one = 1_u64.to_ne_bytes();
    // SAFETY: `one` is a live 8-byte buffer; `fd` is an eventfd the signal table published and
    // never closes in this process.
    unsafe { libc::write(fd, one.as_ptr().cast(), one.len()) };
}

/// The calling thread's `errno` slot.
fn errno_slot() -> *mut c_int {
    // SAFETY: no argument; the C library answers the calling thread's slot, live for the thread.
    unsafe { libc::__errno_location() }
}

/// The calling thread's `errno`, read and written by a handler around its work.
pub(crate) fn errno() -> c_int {
    // SAFETY: the calling thread's `errno` slot, live and aligned for the thread's life.
    unsafe { *errno_slot() }
}

/// Sets the calling thread's `errno`.
pub(crate) fn set_errno(e: c_int) {
    // SAFETY: as for `errno`.
    unsafe { *errno_slot() = e };
}
