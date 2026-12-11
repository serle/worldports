//! The world tier's one test binary: every conformance case on `Host`, on `parts! {}` and on a
//! world built from the contract alone, plus composition, the kernel floor and the clocks.

mod cells_fork;
mod clock;
mod compile;
mod conformance;
mod env;
mod every_part;
mod flags;
mod fs_descriptors;
mod fs_storage;
mod host;
mod kernel;
mod loader;
mod mixed;
mod net;
mod net_blocking;
mod net_facts;
mod net_messages;
mod net_resolve;
mod net_rewrap;
mod os_kept;
mod os_memory;
mod os_poller;
mod os_process;
mod os_ring;
mod os_ring_closing;
mod os_ring_messages;
mod os_ring_ops;
mod other_parts;
mod parts;
mod processes;
mod processes_start;
mod random;
mod raw_calls;
mod reach;
mod signals;
mod simulator;
mod simulator_cases;
mod sites;
mod threads;
mod wall_time;
mod workers;

use std::{
    env::var_os,
    fs::remove_dir_all,
    io::{self, Write as _},
    ops::Deref,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
    thread,
};

use outside::Bench;
use worldports::{Env, World};
use worldports_host::Host;

/// A directory no other case uses, under the world's temporary directory.
fn scratch<W: World>(w: &W, case: &str) -> Scratch {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    Scratch(w.env().temp_dir().join(format!("worldports-{}-{case}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed))))
}

/// A case's directory, removed from the real files when the case ends. A world whose files are
/// in memory never created it there, so there is nothing to remove.
struct Scratch(PathBuf);

impl Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A case that failed before creating its directory leaves nothing to remove.
        let _ = remove_dir_all(&self.0);
    }
}

/// Runs `case` on each world a conformance case must hold for, naming the world on failure.
macro_rules! on_every_world {
    ($case:path) => {{
        $case(&$crate::Host, "Host");
        $case(&::worldports_host::parts! {}, "parts! {}");
        $case(&$crate::Bench::new(), "outside Bench");
    }};
}
pub(crate) use on_every_world;

/// A call's answer as the cases compare it: `ok`, or the errno's number.
fn shape<T>(r: &io::Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(-1)),
    }
}

/// The answers of one case on two worlds, which must be alike.
#[track_caller]
fn alike(first: &[String], second: &[String]) {
    assert_eq!(first, second, "one world answered {first:?}, the other {second:?}");
}

/// Whether this test has its process to itself, as under nextest (`cargo xtask test`), which runs
/// each test in a process of its own. Under `cargo test` the tests share one process, and a case
/// whose answer depends on what else is mapped there says it is skipped and returns at once.
fn alone() -> bool {
    let alone = var_os("NEXTEST").is_some();
    if !alone {
        let test = thread::current().name().unwrap_or("this test").to_owned();
        // Straight to the process's stderr, past the test harness's capture, so the skip shows.
        let _ = writeln!(io::stderr(), "skipped {test}: its answer depends on the process's other mappings, so it runs only under nextest");
    }
    alone
}
