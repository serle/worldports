//! Every call of every part told to the kernel as itself, once: one `enter` and one `leave`, at the
//! program's line, with nothing told in between.
//!
//! Doors: `conformance::told_once`, `WorldExt::at`, and every call of the parts the programs make.

mod ending;
mod failures;
mod files;
mod memory;
mod net;
mod parts;
mod process;
mod processes;
mod ring;
mod sharing;
mod signals;
mod threads;
mod waits;

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use worldports::{
    Fs, World,
    conformance::{Breach, ObservedRun, Program, RunEnd, Step, told_once},
};
use worldports_host::conformance::{HostRun, PartsRun};

use crate::raw_calls::catalogue;

/// The lines a program made its labelled calls on, in order.
#[derive(Default)]
pub(crate) struct Lines(Vec<u32>);
impl Lines {
    pub(crate) fn push(&mut self, line: u32) {
        self.0.push(line);
    }
    /// The lines as a [`Program`] answers them.
    pub(crate) fn text(&self) -> String {
        format!("{:?}", self.0)
    }
}

/// Makes every call the programs make, for a kernel that watches them.
pub(crate) fn programs<W: World>(w: &W) {
    for program in [
        files::files,
        waits::waits,
        waits::words,
        ring::ring,
        net::sockets,
        net::facts,
        processes::processes,
        parts::random,
        parts::env,
        parts::loader,
        threads::threads,
        memory::memory,
        memory::shared,
        process::process,
        process::devices,
        signals::signals,
    ] {
        program(w.clone(), "").expect("no program breaks a promise");
    }
}

/// `told!(lines, w, fs_calls::Read, read(&path))`: makes the call at a site, and keeps its line.
macro_rules! told {
    ($lines:expr, $w:expr, $module:ident::$Call:ident, $method:ident($($arg:expr),*)) => {{
        $lines.push(line!());
        $w.at(::worldports::Site::<$module::$Call>::__new("told.once")).$method($($arg),*)
    }};
}
pub(crate) use told;

/// Runs `program`, checks that each of its labelled calls was told once, at its own line, and
/// answers their entries.
#[track_caller]
fn entries<R: ObservedRun>(world: &R, program: Program<R::World>) -> BTreeSet<String> {
    let (end, steps) = world.run(&[], program, "");
    let RunEnd::Finished { output, .. } = end else { panic!("{end:?}") };
    let checked = told_once(&steps).unwrap_or_else(|b| panic!("{b}"));
    let mut lines = vec![];
    let mut labelled = false;
    for step in &steps {
        match step {
            Step::EnteredSite { .. } => labelled = true,
            Step::LeftSite => labelled = false,
            // A release inside a call is told at the line of its drop, not at the program's.
            Step::Entered { line, entry, .. } if labelled && entry.contains('.') => lines.push(*line),
            _ => {}
        }
    }
    assert_eq!(format!("{lines:?}"), output, "a call was told at another line than the program's");
    checked.into_iter().collect()
}

/// The entries of the catalogue under `part` that `checked` lacks.
fn missing(part: &str, checked: &BTreeSet<String>) -> Vec<&'static str> {
    catalogue().into_iter().filter(|e| e.starts_with(part) && !checked.contains(*e)).collect()
}

/// The entries `program` made, each told once at its line, the same over a world of parts and over
/// `Host`.
macro_rules! told_once_by {
    ($program:path) => {{
        let checked = entries(&PartsRun, Program::new($program));
        assert_eq!(checked, entries(&HostRun, Program::new($program)));
        checked
    }};
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_file_call_is_told_once_at_the_programs_line() {
    assert_eq!(missing("fs.", &told_once_by!(files::files)), [""; 0]);
}

/// One `enter` and one `leave` for a wait, however many times it looks.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_wait_on_a_descriptor_is_told_once_at_the_programs_line() {
    let mut checked = told_once_by!(waits::waits);
    checked.extend(told_once_by!(ring::ring));
    assert_eq!(missing("os.poll", &checked), [""; 0]);
    assert_eq!(missing("os.eventfd", &checked), [""; 0]);
    assert_eq!(missing("os.ring_", &checked), [""; 0]);
    let checked = told_once_by!(processes::processes);
    assert_eq!(missing("processes.", &checked), ["processes.exit", "processes.fork_worker_by"]);
}

/// A call made of other calls is told as itself, and they are not told.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_composed_call_is_told_once_as_itself() {
    let mut checked = told_once_by!(net::sockets);
    checked.extend(told_once_by!(net::facts));
    // What a process with no card's clock and no capability cannot make: `net_facts` says why.
    assert_eq!(missing("net.", &checked), ["net.phc_gettime", "net.phc_offset", "net.xdp_bind", "net.xdp_kick_tx", "net.xdp_kick_rx"]);
    assert_eq!(missing("random.", &told_once_by!(parts::random)), [""; 0]);
}

/// The environment and the loader hold no kernel method, and tell their kernel all the same.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_call_of_the_environment_and_the_loader_is_told_once() {
    assert_eq!(missing("env.", &told_once_by!(parts::env)), [""; 0]);
    assert_eq!(missing("loader.", &told_once_by!(parts::loader)), [""; 0]);
}

/// A call with nothing to refuse is told for counting: the threads' locks and waits, the waits on a
/// word and the machine's facts. With them the system calls part is whole: its memory, process and
/// device calls beside the waits and the ring's.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_other_call_of_the_system_and_of_threads_is_told_once_at_the_programs_line() {
    assert_eq!(missing("threads.", &told_once_by!(threads::threads)), [""; 0]);
    let mut checked = told_once_by!(waits::waits);
    for more in [
        told_once_by!(waits::words),
        told_once_by!(ring::ring),
        told_once_by!(memory::memory),
        told_once_by!(process::process),
        told_once_by!(process::devices),
        told_once_by!(sharing::sharing),
    ] {
        checked.extend(more);
    }
    assert_eq!(missing("os.", &checked), [""; 0]);
}

/// The shared-memory part's calls and the signals part's.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_call_of_shared_memory_and_of_signals_is_told_once_at_the_programs_line() {
    assert_eq!(missing("shm.", &told_once_by!(memory::shared)), [""; 0]);
    assert_eq!(missing("signals.", &told_once_by!(signals::signals)), [""; 0]);
}

/// A call made past the kernel, one made twice, and one that tells of the call it is made of.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_call_told_any_other_way_is_caught() {
    /// The files part as it would be with one call not told, or told of twice.
    fn wrong<W: World>(w: W, how: &str) -> Result<String, Breach> {
        let none = Path::new("/none/spx.close");
        w.enter_site("told.planted", "fs.read");
        match how {
            "untold" => drop(fs::read(none)),
            "twice" => drop((w.fs().read(none), w.fs().read(none))),
            "as another" => drop(w.fs().read_to_string(none)),
            _ => drop(w.fs().read(none)),
        }
        w.leave_site();
        Ok(PathBuf::from(none).display().to_string())
    }
    let check = |how| told_once(&PartsRun.run(&[], Program::new(wrong), how).1).map_err(|b| b.to_string());
    assert_eq!(check("once"), Ok(vec!["fs.read".to_owned()]));
    assert_eq!(check("untold"), Err("told_once: `Kernel::enter` was told nothing of `fs.read`".to_owned()));
    assert!(check("twice").is_err() && check("as another").is_err());
}
