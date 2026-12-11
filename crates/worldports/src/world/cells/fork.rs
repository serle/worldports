//! The process's fork generation, each thread's list of the cells it is initialising, and the
//! `pthread_atfork` child handler that moves the generation and re-marks the forking thread's
//! claims, registered at load from `.init_array`.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::{process, sync::OnceLock, thread_local};

use super::slot::{Claims, Generation, Slot, remark};

thread_local! {
    /// The cells this thread is initialising, in every world.
    pub(crate) static CLAIMS: Claims<'static, Slot> = const { Claims::new() };
}

/// The highest generation handed out in this process or an ancestor: ordinary memory, so a child
/// inherits it and draws a generation above every mark it inherited.
static ISSUED: AtomicU32 = AtomicU32::new(1);

/// This process's generation as of its last change: the generation the steps read when the page
/// could not be mapped.
static LAST: AtomicU32 = AtomicU32::new(1);

/// This process's generation on a page the kernel zeroes in every child (`MADV_WIPEONFORK`), so
/// a child made without the handler (`_Fork`, a raw `clone`) reads 0 and draws a fresh one. Set
/// once, at load; absent when the page could not be mapped, or under Miri and loom.
static PAGE: OnceLock<&'static AtomicU32> = OnceLock::new();

/// The process's fork generation.
pub(crate) struct ProcessGeneration;

impl Generation for ProcessGeneration {
    #[inline]
    fn current(&self) -> u32 {
        let Some(word) = PAGE.get() else {
            return LAST.load(Relaxed);
        };
        match word.load(Relaxed) {
            0 => fresh(word),
            generation => generation,
        }
    }
}

/// Draws a generation in a child that no handler entered, above every one its parent issued.
#[cold]
fn fresh(word: &AtomicU32) -> u32 {
    let drawn = ISSUED.fetch_add(1, Relaxed) + 1;
    match word.compare_exchange(0, drawn, Relaxed, Relaxed) {
        Ok(_) => {
            LAST.store(drawn, Relaxed);
            drawn
        }
        Err(other) => other,
    }
}

/// Moves the process to a new generation and re-marks the calling thread's claims to it: the
/// child handler's step.
pub(super) fn enter_child() {
    let to = ISSUED.load(Relaxed) + 1;
    ISSUED.store(to, Relaxed);
    LAST.store(to, Relaxed);
    if let Some(word) = PAGE.get() {
        word.store(to, Relaxed);
    }
    CLAIMS.with(|claims| remark(claims, to));
}

/// Enters a child made without glibc's `fork`, as worldports' fork handler would have.
///
/// The process takes a new fork generation, and each cell the calling thread is initialising is
/// re-marked as its own in it.
///
/// A child of `_Fork`, or of `clone` without `CLONE_VM`, runs no fork handler; a fork server's or
/// a test harness's raw-clone path that keeps a world's cells calls this in the child instead. A
/// `vfork` or `CLONE_VM` child shares its parent's memory: it never calls this, and only execs or
/// `_exit`s. A simulator that models fork never calls it.
///
/// In a debug build it aborts the process when its generation page shows a process that was
/// not wiped at the fork: one that shares its parent's memory, ran the fork handler, or looked at
/// a cell first.
///
/// The check misses one case: a `vfork` or `CLONE_VM` child whose parent has never looked at a
/// cell, as the shared page still reads 0. That case goes undetected and is harmless: with no
/// look, no claim exists that the call could make look stale, and the one effect is that the
/// generation moves, for the parent too.
///
/// # Safety
///
/// The caller is a child with its own copy of its parent's memory, made by `_Fork` or by `clone`
/// without `CLONE_VM`, on that child's only thread, before any world call. Called anywhere else,
/// it makes a claim another thread still holds look stale, and that cell's `init` runs twice: in
/// a `vfork` or `CLONE_VM` child those writes land in the parent, and in a process that did not
/// fork it moves the generation for every world of the process.
#[expect(unsafe_code, reason = "a promise the compiler cannot check: the `# Safety` section states it")]
pub unsafe fn enter_forked_child() {
    // A wiped page reads 0 until the first look draws a generation: anything else is a process
    // that shares its parent's page or has moved past its entry. Abort, not panic: an unwind in a
    // `vfork` child would run on its parent's stack.
    if cfg!(debug_assertions) && PAGE.get().is_some_and(|word| word.load(Relaxed) != 0) {
        process::abort();
    }
    enter_child();
}

/// Zeroes the generation page, as the kernel does in a child: for the tests that stand for one.
#[cfg(test)]
pub(crate) fn wipe_page() {
    if let Some(word) = PAGE.get() {
        word.store(0, Relaxed);
    }
}

#[cfg(not(any(miri, worldports_loom)))]
mod at_load {
    //! The load-time constructor: it maps the generation's page and registers the child handler
    //! before `main`, while no other thread exists, so no claim precedes it and no
    //! half-registered state can be copied into a child.

    use core::{
        ffi::{c_int, c_long, c_void},
        ptr,
        sync::atomic::{AtomicU32, Ordering::Relaxed},
    };

    use super::{LAST, PAGE, enter_child};

    const PROT_READ_WRITE: c_int = 0x1 | 0x2;
    const MAP_PRIVATE_ANONYMOUS: c_int = 0x02 | 0x20;
    const MADV_WIPEONFORK: c_int = 18;
    const PAGE_LEN: usize = 4096;

    #[expect(unsafe_code, reason = "the C library's declarations: the contract has no libc dependency")]
    unsafe extern "C" {
        safe fn pthread_atfork(prepare: Option<extern "C" fn()>, parent: Option<extern "C" fn()>, child: Option<extern "C" fn()>) -> c_int;
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, offset: c_long) -> *mut c_void;
        fn madvise(addr: *mut c_void, len: usize, advice: c_int) -> c_int;
    }

    /// The constructor's entry in `.init_array`, which the loader runs before `main`.
    ///
    /// `#[used]` links it into every program of the crate: without it, whether the object holding
    /// it is linked would turn on which codegen unit the compiler put it in.
    #[expect(unsafe_code, reason = "a link section: the loader calls each entry of `.init_array` as a constructor")]
    #[used]
    #[unsafe(link_section = ".init_array")]
    static AT_LOAD: extern "C" fn() = at_load;

    extern "C" fn at_load() {
        if let Some(word) = map_page() {
            word.store(LAST.load(Relaxed), Relaxed);
            let _ = PAGE.set(word);
        }
        // A refusal (`ENOMEM`) leaves no handler: a child of `fork` then draws its generation
        // from the wiped page, as a raw clone's does, without the forking thread's re-marks.
        let _ = pthread_atfork(None, None, Some(child));
    }

    /// The child handler: glibc runs it in the child's only thread before `fork` returns there.
    extern "C" fn child() {
        enter_child();
    }

    /// Maps one private page the kernel zeroes in every child; `None` when the kernel refuses.
    #[expect(unsafe_code, reason = "a mapping of the process's own, made once at load")]
    fn map_page() -> Option<&'static AtomicU32> {
        // SAFETY: a null hint with no `MAP_FIXED` maps fresh memory, replacing none.
        let page = unsafe { mmap(ptr::null_mut(), PAGE_LEN, PROT_READ_WRITE, MAP_PRIVATE_ANONYMOUS, -1, 0) };
        if page.is_null() || page.addr() == usize::MAX {
            return None;
        }
        // SAFETY: `page` is the mapping just made, page-aligned and `PAGE_LEN` long.
        if unsafe { madvise(page, PAGE_LEN, MADV_WIPEONFORK) } != 0 {
            return None;
        }
        // SAFETY: the mapping is never unmapped, zeroed (a valid `AtomicU32`), page-aligned, and
        // only ever accessed through this one atomic.
        Some(unsafe { AtomicU32::from_ptr(page.cast()) })
    }
}
