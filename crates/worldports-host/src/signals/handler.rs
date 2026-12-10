//! The process's signal table, its guard on a wipe-on-fork page, and the handler every
//! subscribed signal runs.
//!
//! The handler runs at any instruction of any thread, so it makes only loads, compare-and-swaps
//! and one `write(2)` per claimed slot, directly, never through a `Kernel`.

use core::{
    ffi::c_void,
    ptr,
    sync::atomic::{
        AtomicI32, AtomicPtr, AtomicU32, AtomicU64,
        Ordering::{AcqRel, Acquire},
    },
};
use std::{io, thread};

use super::table::{self, ARMED, Slot};
use crate::linux::signal as raw;

/// How many subscriptions may live at once in the process.
pub(crate) const SLOTS: usize = 64;

/// The process's slots.
static TABLE: [Slot<AtomicU64, AtomicI32>; SLOTS] = [const { Slot::empty() }; SLOTS];

/// The guard word before its page is mapped: a handler reads it as "not armed".
static UNMAPPED: AtomicU32 = AtomicU32::new(0);

/// The guard word: [`UNMAPPED`], or the first word of a page the kernel wipes in every forked
/// child, published once and never unmapped.
static GUARD: AtomicPtr<AtomicU32> = AtomicPtr::new(ptr::from_ref(&UNMAPPED).cast_mut());

/// The table's slots.
pub(crate) fn slots() -> &'static [Slot<AtomicU64, AtomicI32>] {
    &TABLE
}

/// The guard word, mapping its page on the first use in the process. A thread that loses the
/// race to publish leaves its own page mapped and unused: one page, once.
fn guard() -> io::Result<&'static AtomicU32> {
    let now = GUARD.load(Acquire);
    if !ptr::eq(now, &raw const UNMAPPED) {
        // SAFETY: not `UNMAPPED`, so a published page's first word, never unmapped.
        return Ok(unsafe { &*now });
    }
    let fresh = raw::wipe_on_fork_word()?;
    match GUARD.compare_exchange(now, ptr::from_ref(fresh).cast_mut(), AcqRel, Acquire) {
        Ok(_) => Ok(fresh),
        // SAFETY: the winner's page, published once and never unmapped.
        Err(winner) => Ok(unsafe { &*winner }),
    }
}

/// Makes the table this process's, resetting it on the first use in a forked child.
///
/// # Errors
///
/// As `mmap(2)` and `madvise(2)`, on the first use in the process only.
pub(crate) fn arm() -> io::Result<()> {
    table::arm(guard()?, &TABLE, thread::yield_now);
    Ok(())
}

/// The handler of every subscribed signal: a delivery of `sig` bumps and rings each slot
/// claimed for it, once the guard says the table is this process's. It saves and restores
/// `errno`, which its `write` may change.
pub(crate) extern "C" fn on_signal(sig: i32, _info: *mut c_void, _context: *mut c_void) {
    let errno = raw::errno();
    let word = GUARD.load(Acquire);
    // SAFETY: `GUARD` always points at a live word: `UNMAPPED`, a static, or a published page's
    // first word, never unmapped.
    if unsafe { &*word }.load(Acquire) == ARMED {
        table::deliver(&TABLE, sig, raw::ring);
    }
    raw::set_errno(errno);
}

/// Whether `handler` is [`on_signal`]: the table's own handler, compared by the address the
/// kernel stores. `on_signal` is one function of this crate, never inlined into a pointer, so
/// its address is the one `subscribe` installed.
pub(crate) fn is_ours(handler: extern "C" fn(i32, *mut c_void, *mut c_void)) -> bool {
    let ours: extern "C" fn(i32, *mut c_void, *mut c_void) = on_signal;
    ptr::fn_addr_eq(handler, ours)
}
