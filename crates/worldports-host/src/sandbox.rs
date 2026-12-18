//! `Sandbox`: the real kernel, which panics at each call it denies.

use core::fmt;
use std::{io, thread};

use worldports::{CallFacts, LibraryCalls, LibraryRow, Reach, Verdict};

use crate::{Kernel, RawCall, SiteObserver, TypedCall};

/// A kernel that makes every call for real except the ones it denies, where it panics.
///
/// A denied call panics before it is made, naming the call, its arguments and the program's line,
/// so code that ignores an error or falls back on one cannot hide it. It guards the parts made
/// over it: a part a world replaces makes its own calls.
///
/// # Names
///
/// Each name it is given is one of four things, and any other is refused when the sandbox is
/// made, so that a misspelt name cannot make a sandbox that denies nothing:
///
/// - a part that has calls: `"fs"`, `"os"`, `"clock"`;
/// - one call of a part, by its entry: `"os.munmap"`;
/// - a library, by the word before the dot in the entries its `library_calls!` table declares:
///   `"ibverbs"` for a table of `ibverbs.post_send` and `ibverbs.dereg_mr`. It is not the
///   library's file (`libibverbs.so.1`) and not its crate;
/// - one call of a library, by its entry: `"ibverbs.post_send"`.
///
/// A library is known by its table. [`denying`](Self::denying) knows the tables linked into the
/// binary ([`LibraryCalls::linked`]: a build with worldports' feature `site_tables`, and not under
/// Miri); [`denying_with`](Self::denying_with) is also given tables, for any other build.
///
/// # What a denial covers
///
/// A name denies the calls *told under that name*, and nothing a call of another name does
/// underneath. The world tells each call once, as itself, so:
///
/// - a composed call is its own entry. Denying `"os.eventfd_read"` leaves `os.eventfd_read_by`
///   free to read, and denying `"fs.read"` leaves `fs.read_to_string`;
/// - a library set is its own entry. Denying `"loader.open_set"` denies a set and every member
///   with it; denying `"loader.open"` leaves a set free to load the same files, and the memory
///   file a set is read from is made with `"os"` denied;
/// - a part's own work for another part is told to nobody. With `"fs"`, `"env"` and `"os"`
///   denied, `processes.spawn` still searches `PATH`, reads the environment and makes pipes;
///   `shm.create`, `signals.subscribe` and `threads.spawn` still make their system calls;
/// - a timed call reads the clock itself. With `"clock"` denied, `clock().now()` panics, and
///   `os.spin_until_by`, `os.eventfd_read_by` and `threads.park_by` still read the time for their
///   deadlines, as does the raw clock a part hands out (`os().clock()`);
/// - the raw calls of the kernel are not typed calls: `os().kernel().getpid()` is made with
///   `"os.getpid"` denied.
///
/// So `denying(&["fs"])` means "this code makes no call of the `fs` part", not "this code
/// causes no file access". To keep a path from a system call whoever makes it, write a
/// [`Kernel`] whose [`admits_real`](Kernel::admits_real) refuses the raw call.
///
/// Two calls are let through though denied: one that must run ([`TypedCall::must_run`]: a
/// resource's release, a library's `run_always`), and any call on a thread that is already
/// unwinding, where a second panic would end the process.
///
/// It is a testing aid and no security boundary: a call made around the world, such as one of
/// `std::fs`, never reaches it.
///
/// ```
/// use std::panic::catch_unwind;
///
/// use worldports::prelude::*;
/// use worldports_host::{Sandbox, parts};
///
/// let w = parts! { kernel: Sandbox::denying(&["fs", "net"]) };
/// assert!(w.os().page_size().get() >= 4096); // every other part is real
/// let denied = catch_unwind(|| w.fs().read_to_string("/etc/hostname")).unwrap_err();
/// assert_eq!(denied.downcast_ref::<String>().unwrap(), "sandboxed: fs.read_to_string(/etc/hostname)");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Sandbox {
    denied: &'static [&'static str],
}

impl Sandbox {
    /// Returns the kernel that denies each call `denied` names: a part or a library by its name
    /// (`"fs"`), a call by its entry (`"os.munmap"`).
    ///
    /// # Panics
    ///
    /// If a name is no part that has calls, no call of a part, and neither a library nor a call
    /// of a table linked into the binary. The message lists what is accepted.
    #[must_use]
    #[track_caller]
    pub fn denying(denied: &'static [&'static str]) -> Self {
        Self::denying_with(&[], denied)
    }

    /// Returns the kernel that denies each call `denied` names, as [`denying`](Self::denying)
    /// does, knowing the libraries of `libraries` as well as those linked into the binary: for a
    /// build that links no table (without worldports' feature `site_tables`, or under Miri).
    ///
    /// # Panics
    ///
    /// As [`denying`](Self::denying), with `libraries` among the tables a name may be of.
    #[must_use]
    #[track_caller]
    pub fn denying_with(libraries: &[LibraryCalls], denied: &'static [&'static str]) -> Self {
        let declared = || libraries.iter().chain(LibraryCalls::linked()).flat_map(|table| table.rows().iter().map(LibraryRow::entry));
        for name in denied {
            let known = if name.contains('.') {
                CallFacts::system(name).is_some() || declared().any(|entry| entry == *name)
            } else {
                CallFacts::system_entries().chain(declared()).any(|entry| owner(entry) == *name)
            };
            assert!(known, "a sandbox was told to deny `{name}`, which is none of the names it accepts: {}", Accepted(libraries));
        }
        Self { denied }
    }

    /// Returns whether the call `entry` (`"fs.sync_all"`) is denied, by its own name or by its
    /// part's or library's.
    #[must_use]
    pub fn denies(&self, entry: &str) -> bool {
        self.denied.iter().any(|name| *name == entry || *name == owner(entry))
    }

    /// Panics if `call` is denied, unless it must run or the thread is unwinding.
    #[inline]
    #[track_caller]
    fn admit(&self, call: &TypedCall<'_>) {
        if self.denies(call.entry()) && !call.must_run() && !thread::panicking() {
            panic!("sandboxed: {}({call})", call.entry());
        }
    }
}

/// Returns the part or the library of the call `entry`: the word before its dot.
fn owner(entry: &str) -> &str {
    entry.split_once('.').map_or(entry, |(owner, _)| owner)
}

/// The names a sandbox accepts, with these tables' libraries among them, as its refusal lists them.
struct Accepted<'a>(&'a [LibraryCalls]);
impl fmt::Display for Accepted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<&str> = CallFacts::system_entries().map(owner).collect();
        parts.dedup();
        let mut libraries: Vec<&str> = self
            .0
            .iter()
            .chain(LibraryCalls::linked())
            .flat_map(|table| table.rows().iter().map(|row| owner(row.entry())))
            .collect();
        libraries.sort_unstable();
        libraries.dedup();
        write!(f, "a part ({}), one of its calls (`os.munmap`), ", parts.join(", "))?;
        if libraries.is_empty() {
            f.write_str("or a library or one of its calls (`ibverbs`, `ibverbs.post_send`), of which this build knows none: a library is known by its `library_calls!` table, linked with worldports' feature `site_tables` or given to `Sandbox::denying_with`")
        } else {
            write!(f, "a library whose `library_calls!` table is linked or given ({}), or one of its calls", libraries.join(", "))
        }
    }
}

impl SiteObserver for Sandbox {
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict {
        self.admit(call);
        Verdict::Run
    }
}

// SAFETY: every call is the real one; `enter` makes none, and panics or answers `Ok`.
unsafe impl Kernel for Sandbox {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        self.admit(call);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::{ffi::c_int, num::NonZeroI32};
    use std::panic::catch_unwind;

    use worldports::{ByCode, Call, Code, LibraryCall, library_calls};

    use super::Sandbox;

    enum Post {}
    impl Call for Post {
        const ENTRY: &'static str = "probe.post";
    }
    impl LibraryCall for Post {
        type Handle = u64;
        type Returned = c_int;
        type Fails = ByCode;
        const CODES: &'static [Code] = &[("ENOMEM", NonZeroI32::new(12).unwrap())];
        const MAY_WAIT: bool = false;
        const MOVES_OWNERSHIP: bool = false;
    }

    library_calls! { "libprobe.so.1": [Post] }

    /// What making a sandbox of `denied` panicked with.
    fn refusal(denied: &'static [&'static str]) -> String {
        *catch_unwind(|| Sandbox::denying_with(&[library_calls::TABLE], denied))
            .expect_err("refused")
            .downcast::<String>()
            .expect("a formatted message")
    }

    #[test]
    fn a_library_is_known_by_the_table_it_is_given() {
        let sandbox = Sandbox::denying_with(&[library_calls::TABLE], &["probe", "os.munmap"]);
        assert_eq!(["probe.post", "os.munmap", "os.mmap_anon"].map(|entry| sandbox.denies(entry)), [true, true, false]);
        assert!(Sandbox::denying_with(&[library_calls::TABLE], &["probe.post"]).denies("probe.post"));
    }

    #[test]
    fn a_name_that_is_no_part_no_library_and_no_call_is_refused_with_what_is_accepted() {
        // Which other tables are linked depends on the build: the given one is always listed.
        let text = refusal(&["prob"]);
        let libraries = text
            .strip_prefix(
                "a sandbox was told to deny `prob`, which is none of the names it accepts: \
                 a part (clock, fs, random, threads, shm, env, os, loader, net, processes, signals), one of its calls (`os.munmap`), \
                 a library whose `library_calls!` table is linked or given (",
            )
            .and_then(|rest| rest.strip_suffix("), or one of its calls"))
            .expect("the names it accepts");
        assert!(libraries.split(", ").any(|library| library == "probe"), "{libraries}");
        for unknown in [
            &["fss"][..],
            &["Os"],
            &["LibcFd::drop"],
            &["store"],
            &[""],
            &["fs.raed"],
            &["probe.psot"],
            &["libprobe.so.1"],
            &["fs", "probe.send"],
        ] {
            assert!(refusal(unknown).starts_with("a sandbox was told to deny `"), "{unknown:?}");
        }
    }
}
