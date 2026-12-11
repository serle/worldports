//! `enter_forked_child` in a real child: one with its own copy of memory (`_Fork`) enters a
//! generation of its own and leaves its parent's `init` running once; one whose generation page
//! was not wiped (it shares its parent's memory, or ran the fork handler) is refused in a debug
//! build.

use std::{
    ffi::c_int,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc,
    },
    thread,
};

use worldports::{WorldCell, enter_forked_child, prelude::*};
use worldports_host::Host;

unsafe extern "C" {
    /// glibc's `_Fork`: a fork that runs no `pthread_atfork` handler.
    fn _Fork() -> c_int;
}

/// Waits for child `pid` and answers its wait status.
fn status_of(pid: c_int) -> c_int {
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid, "waitpid");
    status
}

#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_child_with_its_own_memory_takes_its_own_generation_and_the_parents_init_runs_once() {
    static CELL: WorldCell<u32> = WorldCell::new();
    static INITS: AtomicUsize = AtomicUsize::new(0);
    let (started, init_started) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let in_init = thread::spawn(move || {
        Host.cached(&CELL, || {
            INITS.fetch_add(1, SeqCst);
            started.send(()).expect("the test waits");
            released.recv().expect("the test releases");
            1
        })
        .copied()
    });
    init_started.recv().expect("init started");
    // SAFETY: the child makes only cell looks and `_exit`.
    let pid = unsafe { _Fork() };
    assert!(pid >= 0, "_Fork");
    if pid == 0 {
        // SAFETY: a `_Fork` child, with its own copy of memory, on its only thread, before any
        // world call.
        unsafe { enter_forked_child() };
        let mine = Host.cached(&CELL, || 7).copied();
        // SAFETY: ends the child at once.
        unsafe { libc::_exit(if mine == Some(7) { 0 } else { 1 }) };
    }
    let status = status_of(pid);
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "the child ended {status:#x}: it must claim the parent's stale mark and answer its own 7"
    );
    assert_eq!(Host.cached(&CELL, || 9), None, "the parent's init is still running");
    release.send(()).expect("the init waits");
    assert_eq!(in_init.join().expect("the init thread"), Some(1));
    assert_eq!(INITS.load(SeqCst), 1, "the parent ran its init once");
    assert_eq!(Host.cached(&CELL, || 9), Some(&1));
}

#[test]
#[cfg(debug_assertions)]
#[cfg_attr(miri, ignore = "fork")]
fn entering_where_the_generation_page_was_not_wiped_aborts() {
    // SAFETY: the child makes one call and ends, by the abort or by `_exit`.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork");
    if pid == 0 {
        // SAFETY: deliberately broken: a `fork` child ran the handler, so its page holds its
        // generation, as a `vfork` child's shared page holds its parent's.
        unsafe { enter_forked_child() };
        // SAFETY: ends the child at once; reaching here means the check did not fire.
        unsafe { libc::_exit(1) };
    }
    let status = status_of(pid);
    assert!(libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGABRT, "the child ended {status:#x}, not by `SIGABRT`");
}
