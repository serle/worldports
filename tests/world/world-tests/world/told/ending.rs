//! The two calls a program over every world cannot make: the worker's, which needs a world made
//! from nothing, and `exit`, which never returns.

use std::{
    io,
    panic::{AssertUnwindSafe, Location, catch_unwind},
    sync::{Arc, Mutex, PoisonError},
};

use worldports::{Reach, WorkerMain, WorkerRequest, WorkerStart, prelude::*};
use worldports_host::{Host, Kernel, LibcProcesses, RawCall, SiteObserver, SystemClock, TypedCall};

/// Keeps what it is told, with the line it was told from, and ends the program by a panic.
#[derive(Clone, Default)]
struct Keeping(Arc<Mutex<Vec<(String, u32)>>>);

impl Keeping {
    #[track_caller]
    fn keep(&self, what: &str, call: &TypedCall<'_>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((format!("{what} {}", call.entry()), Location::caller().line()));
    }
    fn heard(&self) -> Vec<(String, u32)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl SiteObserver for Keeping {}
// SAFETY: every call is the real one; `exit` unwinds, and so never returns.
unsafe impl Kernel for Keeping {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        self.keep("enter", call);
        Ok(())
    }
    fn leave(&self, call: &TypedCall<'_>, _: Result<(), &io::Error>) {
        self.keep("leave", call);
    }
    fn exit(&self, code: u8) -> ! {
        panic!("exited with {code}")
    }
}

/// The worker a kernel with state never starts.
struct Idle;

impl WorkerMain<LibcProcesses<SystemClock, Keeping>> for Idle {
    type World = Host<SystemClock, Keeping>;
    fn main(_: &Self::World, _: WorkerStart<LibcProcesses<SystemClock, Keeping>>) {}
}

#[test]
#[cfg_attr(miri, ignore = "the fork server")]
fn a_workers_start_is_told_once() {
    let k = Keeping::default();
    let w = Host::with_kernel(k.clone());
    let passed = w.clock().now();
    k.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
    let line = line!() + 1;
    let _ = w.processes().fork_worker_by::<Idle>(&WorkerRequest::new(b""), passed);
    let heard: Vec<_> = k.heard().into_iter().map(|(what, at)| (what, at == line)).collect();
    assert_eq!(heard[0], ("enter processes.fork_worker_by".to_owned(), true));
    assert_eq!(heard.iter().map(|h| &*h.0).collect::<Vec<_>>(), ["enter processes.fork_worker_by", "leave processes.fork_worker_by"]);
}

/// An exit is told before it ends the process, and never after.
#[test]
fn an_exit_is_told_once_and_never_leaves() {
    let k = Keeping::default();
    let w = Host::with_kernel(k.clone());
    let line = line!() + 1;
    let ended = catch_unwind(AssertUnwindSafe(|| w.processes().exit(3)));
    assert!(ended.is_err());
    assert_eq!(k.heard(), [("enter processes.exit".to_owned(), line)]);
}
