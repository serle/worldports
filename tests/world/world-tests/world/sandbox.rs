//! The sandbox kernel: a denied call panics at the program's line, naming the call and its
//! arguments; everything else is real; and no call that must run, or that is made while a panic
//! unwinds, is stopped.
//!
//! Doors: `Sandbox::denying`, `parts! { kernel: .. }`, `Host::with_kernel`, `fs.read_to_string`,
//! `os.mmap_anon`, `os.munmap`, `os.page_size`, `clock.now`, `threads.spin_hint`, `env.var_os`,
//! `random.next_u64`, `WorldExt::call`.

use core::{
    cell::Cell,
    ffi::c_int,
    num::{NonZeroI32, NonZeroU64},
    time::Duration,
};
use std::{
    panic::{self, AssertUnwindSafe, Location, catch_unwind},
    process,
    sync::{Arc, Mutex},
};

use worldports::{ByCode, Call, Code, Command, EventfdFlags, ExitStatus, LibraryCall, MapFlags, Prot, conformance::panic_text, prelude::*};
use worldports_host::{Host, Kernel, ManualClock, Sandbox, parts};

use crate::alone;

enum Post {}
impl Call for Post {
    const ENTRY: &'static str = "card.post";
}
impl LibraryCall for Post {
    type Handle = u64;
    type Returned = c_int;
    type Fails = ByCode;
    const CODES: &'static [Code] = &[("ENOMEM", NonZeroI32::new(12).unwrap())];
    const MAY_WAIT: bool = false;
    const MOVES_OWNERSHIP: bool = false;
}

worldports::library_calls! { none: [Post] }

/// What `f` panicked with.
fn panicked<T>(f: impl FnOnce() -> T) -> Option<String> {
    catch_unwind(AssertUnwindSafe(f)).err().map(|p| panic_text(&*p))
}

/// Runs `f` when dropped.
struct OnDrop<F: Fn()>(F);
impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_denied_part_panics_at_each_of_its_calls_and_the_rest_is_real() {
    let w = parts! { kernel: Sandbox::denying(&["fs", "random"]) };
    assert_eq!(panicked(|| w.fs().read_to_string("/etc/hostname")).as_deref(), Some("sandboxed: fs.read_to_string(/etc/hostname)"));
    assert!(panicked(|| w.random().next_u64()).expect("denied").starts_with("sandboxed: random.next_u64("));
    assert!(w.os().page_size().get() >= 4096);
    assert!(w.env().var_os("PATH").is_some());
    w.threads().spin_hint();
    assert!(w.clock().now() <= w.clock().now());
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_denied_call_panics_and_its_parts_other_calls_and_its_resources_release_are_real() {
    let w = Host::with_kernel(Sandbox::denying(&["os.munmap"]));
    let map = w.os().mmap_anon(8192, Prot::READ | Prot::WRITE, MapFlags::PRIVATE).expect("`os.mmap_anon` is not denied");
    let text = panicked(|| w.os().munmap(map, 0..4096).map(drop).map_err(drop)).expect("denied");
    assert!(text.starts_with("sandboxed: os.munmap("), "{text}");
    // A mapping's drop unmaps it under its own name, as a call that must run.
    drop(w.os().mmap_anon(4096, Prot::READ, MapFlags::PRIVATE).expect("`os.mmap_anon` is not denied"));
}

#[test]
fn a_denied_clock_panics_whichever_clock_the_world_has() {
    let w = parts! { kernel: Sandbox::denying(&["clock.now"]), clock: ManualClock::at("2026-12-16T14:30:00Z") };
    assert!(panicked(|| w.clock().now()).expect("denied").starts_with("sandboxed: clock.now("));
}

#[test]
fn a_denied_library_call_panics_unless_it_must_run() {
    for denied in [&["card"][..], &["card.post"]] {
        let (w, made) = (parts! { kernel: Sandbox::denying(denied) }, Cell::new(0));
        let post = || {
            made.set(made.get() + 1);
            0
        };
        assert_eq!(panicked(|| w.call::<Post>(7).args(format_args!("wr 3")).run(post)).as_deref(), Some("sandboxed: card.post(wr 3)"));
        assert_eq!(made.get(), 0);
        assert_eq!((w.call::<Post>(7).run_always(post), made.get()), (0, 1));
    }
    assert_eq!(parts! { kernel: Sandbox::denying(&["fs"]) }.call::<Post>(7).run(|| 3), 3);
}

/// A second panic while the first unwinds would end the process.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_denied_call_made_while_a_panic_unwinds_is_let_through() {
    let w = parts! { kernel: Sandbox::denying(&["fs"]) };
    let read = Cell::new(false);
    let text = panicked(|| {
        let _reads = OnDrop(|| read.set(w.fs().read_to_string("/proc/self/comm").is_ok()));
        panic!("the program panics");
    });
    assert_eq!((text.as_deref(), read.get()), (Some("the program panics"), true));
}

#[test]
fn the_panic_is_at_the_programs_line() {
    if !alone() {
        return;
    }
    let at: Arc<Mutex<Option<(String, u32)>>> = Arc::default();
    let seen = Arc::clone(&at);
    panic::set_hook(Box::new(move |info| {
        *seen.lock().expect("never poisoned") = info.location().map(|l| (l.file().to_owned(), l.line()));
    }));
    let w = parts! { kernel: Sandbox::denying(&["env"]) };
    let (here, denied) = (Location::caller(), panicked(|| w.env().var_os("PATH")));
    drop(panic::take_hook());
    assert!(denied.is_some());
    assert_eq!(at.lock().expect("never poisoned").clone(), Some((here.file().to_owned(), here.line())));
}

/// A sandbox that was made denies something: a name that is no part with calls, no call, and
/// neither a library nor a call of a table it knows is refused, with what it accepts.
#[test]
fn a_name_the_sandbox_does_not_know_is_refused_when_it_is_made() {
    const ACCEPTED: &str = "a part (clock, fs, random, threads, shm, env, os, loader, net, processes, signals), one of its calls (`os.munmap`), \
        a library whose `library_calls!` table is linked or given (";
    for unknown in ["fss", "Os", "LibcFd::drop", "trap", "", "fs.raed", "fs.", "card.psot", "crad", "libcard.so.1"] {
        let text = panicked(|| Sandbox::denying(Box::leak(Box::new([unknown])))).unwrap_or_else(|| panic!("`{unknown}` was accepted"));
        let listed = text
            .strip_prefix(&format!("a sandbox was told to deny `{unknown}`, which is none of the names it accepts: "))
            .expect(&text);
        assert!(listed.starts_with(ACCEPTED) && listed.contains("card") && listed.ends_with("), or one of its calls"), "{listed}");
    }
    let sandbox = Sandbox::denying(&["fs.read", "card", "clock"]);
    assert_eq!(
        ["fs.read", "fs.write", "card.post", "clock.now", "LibcFd::drop", "cards.post"].map(|entry| sandbox.denies(entry)),
        [true, false, true, true, false, false]
    );
    assert!(Sandbox::denying(&["card.post"]).denies("card.post"));
}

/// A name denies the calls told under it, and nothing a call of another name does underneath.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_denial_covers_the_calls_of_its_name_and_not_what_other_calls_do_underneath() {
    let w = parts! { kernel: Sandbox::denying(&["os.eventfd_read", "fs.read", "os.getpid"]) };
    let soon = || Host.clock().now() + Duration::from_millis(2);
    let fd = w.os().eventfd(1, EventfdFlags::empty()).expect("eventfd");
    assert!(panicked(|| w.os().eventfd_read(&fd)).expect("denied").starts_with("sandboxed: os.eventfd_read("));
    assert_eq!(w.os().eventfd_read_by(&fd, soon()).expect("a composed call is its own entry").map(NonZeroU64::get), Some(1));
    assert!(panicked(|| w.fs().read("/proc/self/comm")).expect("denied").starts_with("sandboxed: fs.read("));
    assert!(w.fs().read_to_string("/proc/self/comm").is_ok());
    assert!(panicked(|| w.os().getpid()).expect("denied").starts_with("sandboxed: os.getpid("));
    assert_eq!(w.os().kernel().getpid().as_raw().cast_unsigned(), process::id(), "a raw call of the kernel's is no typed call");

    let w = parts! { kernel: Sandbox::denying(&["clock"]) };
    assert!(panicked(|| w.clock().now()).expect("denied").starts_with("sandboxed: clock.now("));
    let soon = w.os().clock().now() + Duration::from_millis(2);
    assert_eq!(w.os().spin_until_by(&[], soon, || None::<()>), None, "a timed call reads the clock itself");
    assert!(w.os().clock().now() >= soon);

    let w = parts! { kernel: Sandbox::denying(&["fs", "env", "os"]) };
    let (child, _) = w.processes().spawn(&Command::new("true"), &[]).expect("a part's own work for another part is told to nobody");
    assert_eq!(
        w.processes().wait_by(&child, Host.clock().now() + Duration::from_secs(5)).expect("wait_by"),
        Some(ExitStatus::Exited(0))
    );
}
