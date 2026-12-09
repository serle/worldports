# worldports

One value, `World`, that carries every door from a program to the outside world. In production it
is the real one, at zero cost; in a test it is any substitute. For [Linux 7.0 or later](#platform),
on `x86_64` and `aarch64`; `Clock` and `Timestamp` alone build on any target, without `std`.

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0. If you depend on it now, pin an exact
> version (`worldports = "=0.1.0"`).

A program that reads the time, files or environment variables directly cannot be tested at its
edges: a test cannot stop the clock or hand it a different environment. worldports puts every such
door behind one value. The program stores a `W: World` at its root, with the real world as the
default, and calls `w.clock()`, `w.fs()` and `w.env()` instead of `std::time`, `std::fs` and
`std::env`. In production that value is `Host`, which is zero-sized, and most of its calls are the
`std` call itself, inlined. In a test it is the real world with any part replaced.

> **What worldports is, and is not.** worldports is the *contract*. It provides the `World` trait
> and its parts, the real implementation `Host`, and small helpers for swapping a part in a test
> (`parts!`, `ManualClock`). It is **not** a test framework, a mocking library or a simulator, and
> it ships none. Those are built *on* it: anything that implements `World` can stand in for the
> real world, and a program written against `World` runs unchanged on whichever world it is given.

**Who this is for**

- You write a program or a library and want to test how it handles time, files and its
  environment: [Part 1](#part-1-using-a-world).
- You write a test double, or a simulator that answers for a whole world:
  [Part 2](#part-2-implementing-a-world).

## Why worldports

**The goal: test the edges of a system as thoroughly as its logic.** In systems code, most bugs
that reach production live where the program meets the outside world:

- a clock that jumps;
- an `fsync` that fails halfway through a save;
- a configuration variable that is missing;
- a disk that fills up;
- a call that returns `EINTR`.

Unit tests rarely reach these paths. The program calls `std::time`, `std::fs` and `std::env`
directly, and a test cannot get between the program and the operating system. So the paths that
matter most when things go wrong are the ones least tested.

**The idea: make the outside world a value.** worldports gathers every door to the outside into
one type, `World`. A program carries one `w: W` from its root, and code that called
`std::fs::read(p)` calls `w.fs().read(p)` instead. That single change gives four things:

- **Zero cost in production.** The default world, `Host`, is zero-sized, and most of its calls are
  the `std` call they replace, inlined: on `Host`, `w.fs().read(p)` is `std::fs::read(p)`. For
  those calls, a release build is the program you would have written by hand. The few calls that
  differ, among them an async sleep served by a timer thread of worldports' own, are listed in
  [How `Host` differs from calling `std` directly](#how-host-differs-from-calling-std-directly).
- **Control in tests.** Swap any part with `parts! { clock: ManualClock::at(t) }`, and time moves
  only when the test says so. Timeouts, expiries and retries become exact, fast and repeatable, with
  no `sleep` in a test.
- **One seam for every library.** A program and the libraries it uses take the same `w`, so one
  test controls time, files and environment across all of them. No crate needs its own `Clock`
  trait, and two libraries never compete with two fake clocks.
- **Room for full simulation.** `World` is an open trait: anyone can implement it. A deterministic
  simulator built on it can answer every call itself, fail any single one, and replay a failing run
  exactly. The program under test does not change.

### Not another mocking library

There are already good tools for faking an API: mock a trait, stub an HTTP server, swap a
repository for an in-memory one. They work at the level of *your* interfaces. worldports aims lower,
at the boundary between a program and the operating system, for code where that boundary *is* the
hard part:

- memory and device code that maps, pins and shares memory: `mmap` and huge pages, `memfd` and
  seals, NUMA placement, `mlock`, IOMMU mappings;
- storage code whose correctness rests on the exact order of `write`, `fsync` and `rename`;
- concurrency code that waits on futexes and polls file descriptors;
- code that loads a vendor's C library with `dlopen` and calls into it.

**Deterministic simulation testing** (DST) runs a program against a simulated world in which every
source of nondeterminism comes from a seed: time, scheduling, I/O results and failures. Any failing
run can then be replayed exactly. That only works if *every* call to the outside goes through
something the simulator controls, the low-level calls included. A program written against `World`
gives a simulator exactly that:

- the machine's shape (NUMA nodes, huge-page pools, a device that may or may not be present) is a
  declaration in the test, not a property of whichever CI host the test lands on;
- a fault can be injected at any single call;
- a run can be replayed from its seed.

Code that is tested today only by hand, on the one machine with the hardware, can be tested on
every commit. worldports supplies the seam; the simulator that uses it is a separate piece of
software.

In 0.1 the doors are the clock, files and environment. The system-call, memory, shared-memory and
loader doors are planned for 0.2 and later (see [What this release contains](#what-this-release-contains)).

### Where it is going

worldports starts with the clock, files and environment. Later releases are planned to add:

- system calls, shared memory and the dynamic loader;
- named call sites and crash points, so a simulator can fail one particular call, or stop the
  program at one particular step;
- a `Kernel` trait under `Host`, so a test can keep `Host`'s real logic and inject faults only at
  the raw system calls beneath it.

The aim is that a program written against `World` can be tested against the real host, a partly
faked host or a fully simulated machine, with the same code in every case.

**Is it for you?** If your code's correctness depends on time, durability or its environment, as in
a service, a storage engine, a feed handler or a scheduler, yes. If your code is pure computation,
you do not need it.

How worldports compares with other approaches, point by point, is in
[Why one value for every door](#why-one-value-for-every-door).

## Part 1: using a world

### The shortest complete program

**What it does:** a library that reads the last SPX (S&P 500 index) quote a feed handler wrote to
disk, and says how old it is; then a test that moves the clock by hand.
**Use this when:** your code reads the time, a file or an environment variable.

```rust,test_harness
use std::{io, path::PathBuf, time::Duration};

use worldports::{Host, Timestamp, prelude::*};

/// Reads the last SPX quote the feed handler wrote, `<stamp> <bid> <ask>`.
#[derive(Default)]
pub struct QuoteReader<W: World = Host> {
    w: W,
}

impl QuoteReader {
    /// Returns a reader of the real feed directory.
    pub fn new() -> Self {
        Self::in_world(Host)
    }
}

impl<W: World> QuoteReader<W> {
    /// Returns a reader in world `w`.
    pub fn in_world(w: W) -> Self {
        Self { w }
    }

    fn path(&self) -> PathBuf {
        let dir = self.w.env().var("SPX_FEED_DIR").unwrap_or_else(|| "/var/feeds".to_owned());
        PathBuf::from(dir).join("spx.last")
    }

    /// Returns the last quote and its age on the world's clock.
    pub fn last(&self) -> io::Result<(String, Duration)> {
        let text = self.w.fs().read_to_string(self.path())?;
        let (stamp, quote) = text.trim_end().split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let at = Timestamp::parse_rfc3339(stamp).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok((quote.to_owned(), self.w.clock().now().saturating_since(at)))
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, path::PathBuf, time::Duration};

    use worldports::{ManualClock, parts, prelude::*};

    use super::QuoteReader;

    /// The test's directory, removed when the test ends, passed or failed.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The test's environment: one variable.
    #[derive(Clone)]
    struct FeedDir(PathBuf);

    impl Env for FeedDir {
        fn var(&self, key: &str) -> Option<String> {
            (key == "SPX_FEED_DIR").then(|| self.0.display().to_string())
        }
        fn var_os(&self, key: &str) -> Option<OsString> {
            self.var(key).map(OsString::from)
        }
        fn vars(&self) -> Vec<(OsString, OsString)> {
            vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
        }
    }

    #[test]
    fn a_quote_ages_with_the_clock() -> std::io::Result<()> {
        let dir = TempDir(std::env::temp_dir().join(format!("spx-quotes-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0)?;
        std::fs::write(dir.0.join("spx.last"), "2026-12-09T14:30:00Z 6050.25 6050.50\n")?;

        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let reader = QuoteReader::in_world(parts! { clock: clock.clone(), env: FeedDir(dir.0.clone()) });

        clock.advance(Duration::from_secs(90));
        assert_eq!(reader.last()?, ("6050.25 6050.50".to_owned(), Duration::from_secs(90)));
        Ok(())
    }
}
```

Production writes `QuoteReader::new()` and never names a world: `QuoteReader` means
`QuoteReader<Host>`. The terms, in the order they appear:

- **`worldports::prelude`** brings the traits into scope (`World`, `Clock`, `Spawn`, `Fs`,
  `Env`), so their methods can be called. It holds traits only; concrete types are named one by one.
- **`World`** is the trait of a world. Its **parts** are the drawers it hands out, one per kind of
  door: `clock()`, `fs()` and `env()`, each with its own trait (`Clock`, `Fs`, `Env`).
- **`Host`** is the production world, both a type and a constant of the same name. It is
  zero-sized, and its parts are thin calls over `std`: `w.fs().read_to_string(p)` on `Host` is
  `std::fs::read_to_string(p)`.
- **`parts!`** composes a world from the parts a test names, and fills the rest with `Host`'s.
  Here the test replaces the clock and the environment, and keeps `Host`'s real files.
- **`ManualClock`** is a clock that moves only when the test calls `advance`.

### Refusing an old kernel at startup

**What it does:** checks once, at startup, that the kernel is Linux 7.0 or later.
**Use this when:** you write a program's `main`.

```rust
use worldports::{Host, KernelTooOld};

fn main() -> Result<(), KernelTooOld> {
    let host = Host::checked()?; // refuses a kernel older than Linux 7.0
    // build the program's root in `host`: `QuoteReader::in_world(host)`
    Ok(())
}
```

`KernelTooOld` names the running kernel's release and the version required. The constant `Host`
does not check. A program that skips the check runs its calls directly; in debug builds, the
first use of `Host`'s files on an older kernel panics, naming the skipped check.

### Replacing a part in a test

**What it does:** builds the real world with some parts replaced.
**Use this when:** a test needs to control one door and keep the others real.

`parts!` takes `key: value` pairs, each key at most once, in any order:

| Key | Value | When left out |
|---|---|---|
| `clock` | a `Clock` that is also `Spawn` (starts threads) | `SystemClock`, the real clock |
| `fs` | an `Fs`: whole-file reads and writes, listings, metadata | `StdFs`, which is `std::fs` |
| `env` | an `Env`: environment variables, read only | `StdEnv`, which is `std::env` |

A value that is not the part it names is refused where it is written
(`` `{integer}` is not an environment part ``), and an unknown or repeated key is refused naming
the key. `parts! {}` is `Parts::host()`, which behaves as `Host` does.

`parts!` writes a `Parts` value, whose fields are public, so the full literal is the same thing:

```rust
use worldports::{ManualClock, Parts, StdEnv, StdFs};

let w = Parts { clock: ManualClock::at("2026-12-09T14:30:00Z"), fs: StdFs, env: StdEnv };
```

Prefer `parts!`: later releases add parts (system calls, shared memory, the dynamic loader), and
a full literal must name every one, where `parts!` fills them in.

### Moving time

`ManualClock::at(rfc3339)` starts a clock at an instant; `advance(d)` and `advance_to(t)` move it
forward and wake every `block_until` and `sleep_until` whose deadline has passed. Clones share one
timeline. It does not track threads: if a test advances while a worker has not yet reached its
next wait, the worker sees the new time when it gets there. A test that needs "advance, then wait
until every thread has parked" needs a clock that counts threads, which a simulator provides by
implementing `Clock` itself (Part 2).

A thread a program starts goes through its clock, `w.clock().spawn(..)`, so a clock that counts
threads can see it start. On the real clock it is `std::thread::spawn`, and joining it returns the
thread's value or resumes its panic.

### What this release contains

0.1 is the first part of a larger design. It is experimental: names and shapes may still change
before 1.0.

| In 0.1 | Later |
|---|---|
| `World` with `clock`, `fs`, `env` and the kernel check | system calls, shared memory, the dynamic loader, network endpoints and data stores as parts |
| `Fs` whole-file calls: `read`, `read_to_string`, `write`, `read_dir`, `metadata`, `create_dir_all`, `remove_file`, `rename` | file handles, directory descriptors, durability (`sync_all`) and locks |
| `Clock`, `Spawn`, `ProcessClock`, `SystemClock`, `ManualClock`, `Timestamp` | a tokio clock; labelled call sites a simulator can fail one at a time |
| `Host`, `Parts`, `parts!`, `prelude`, `KernelVersion`, `KernelTooOld` | |

New parts are added without changing the existing ones, but until 1.0 any release may also
change an existing name or shape; the CHANGELOG lists every such change. A type that *implements*
a part may need new methods at each 0.x release (Part 2).

### Why one value for every door

| Approach | What it leaves open |
|---|---|
| **Per-call mocks** ([mockall](https://docs.rs/mockall)) | the program still needs a trait to mock; a test of a 40-call recovery path is 40 expectations; nothing covers time, files and system calls as a whole |
| **A trait per dependency, by hand** | every crate invents a slightly different `Clock` trait; two libraries in one program cannot share one fake clock |
| **Global failpoints** ([fail](https://docs.rs/fail)) | the configuration is process-wide, so tests that run in parallel interfere; a failpoint injects a fault but does not control time or answer a read |
| **Simulation runtimes** ([turmoil](https://docs.rs/turmoil), [madsim](https://docs.rs/madsim)) | they replace a runtime the program must already use; files, environment and raw system calls stay outside the simulation |
| **Capabilities** ([cap-std](https://docs.rs/cap-std)) | the aim is security, which files a program may touch; a test can hand over a different directory but cannot move time |

worldports gives a program one value for every door, so every library it calls can take the same
`w`, and one test controls all of them. On `Host` the calls that mirror `std` cost nothing: `Host`
and its parts are zero-sized, every part method is `#[inline]`, and monomorphisation turns
`w.fs().read(p)` on `Host` into `std::fs::read(p)`.

### How `Host` differs from calling `std` directly

Most of `Host`'s calls are the `std` call itself: `read`, `read_to_string`, `write`,
`create_dir_all`, `remove_file`, `rename`, `var_os`, `vars`, `temp_dir`, `now` and `block_until`.
These differ:

- **`sleep_until` on `SystemClock`** has no `std` equivalent. The first async sleep that has to
  wait starts one thread for the whole process, `worldports-timer` (shown as `worldports-time` by
  `ps` and `top`, which cut thread names at 15 bytes), and every sleep is woken from it, so it works
  on any executor.
  - The thread does not survive `fork`: in a child process, a `sleep_until` that has to wait never
    ends.
  - It is not tokio's timer, so tokio's paused time (`time::pause`, `start_paused`) neither moves
    it nor waits for it. A tokio clock is planned for a later release.
- **`read_dir`** reads the whole listing into a `Vec` up front, asks each entry for its type (one
  more `lstat` per entry on a file system that does not report types), and fails on the first
  entry it cannot read.
- **`metadata`** returns worldports' `Metadata` (length, kind and file id), not
  `std::fs::Metadata`.
- **`var`** returns `None` for a value that is not UTF-8, where `std::env::var` returns an error;
  `var_os` returns the value.
- **`spawn(..).join()`** returns the thread's value and resumes its panic, where
  `JoinHandle::join` returns a `Result`.
- **In debug builds,** the first `fs()` checks the kernel once (one `uname`, cached) and panics on
  a kernel older than Linux 7.0. Release builds make no check.

## Part 2: implementing a world

`World` and every part trait are open: any crate may implement them. A test double replaces one
part; a deterministic simulator implements the whole world, answering every call from a model.

- **A part** implements its trait (`Clock` and `Spawn`, `Fs`, `Env`) and is `Clone + Send +
  Sync`: it is its own handle, so a world that keeps state shares it behind an `Arc`.
- **A world** names its parts as associated types and hands them out: `clock()` by value (clones
  share one timeline), the others by reference. It may override `check_kernel` to check a kernel
  it declares as well, with `KernelVersion::check_release`.
- **The values a part returns** have public constructors: `DirEntry::new`, `Metadata::new`,
  `FileId::new`, `ClockJoin::new`, and `From<&std::fs::Metadata>` for `Metadata`.
- **A process clock** (one instance per process) implements `ProcessClock`, and
  `Host::<YourClock>::default()` is the production world on it.

```rust
use std::{
    collections::BTreeMap,
    ffi::OsString,
    sync::{Arc, Mutex},
};

use worldports::{ManualClock, StdFs, prelude::*};

/// An environment a test fills: its variables, shared by every clone.
#[derive(Clone, Default)]
struct MapEnv(Arc<Mutex<BTreeMap<String, String>>>);

impl Env for MapEnv {
    fn var(&self, key: &str) -> Option<String> {
        self.0.lock().expect("never poisoned").get(key).cloned()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.var(key).map(OsString::from)
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.0.lock().expect("never poisoned").iter().map(|(k, v)| (k.into(), v.into())).collect()
    }
}

/// A world of its own: a hand-moved clock, the real files, a filled environment.
#[derive(Clone)]
struct Bench {
    clock: ManualClock,
    env: MapEnv,
}

impl World for Bench {
    type Clock = ManualClock;
    type Fs = StdFs;
    type Env = MapEnv;

    fn clock(&self) -> ManualClock {
        self.clock.clone()
    }
    fn fs(&self) -> &StdFs {
        &StdFs
    }
    fn env(&self) -> &MapEnv {
        &self.env
    }
}

let bench = Bench { clock: ManualClock::at("2026-12-09T14:30:00Z"), env: MapEnv::default() };
bench.env.0.lock().expect("never poisoned").insert("SPX_FEED_DIR".into(), "/srv/feeds".into());
assert_eq!(bench.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
```

**Versioning.** worldports stays 0.x while its interface is shaped. A new method on a part is
simply required, so an implementor may need to add methods at any 0.x release; the CHANGELOG
names each one. Callers can also see breaking changes before 1.0 (see the status note at the top).

## Platform

- With the default `std` feature: Linux 7.0 or later, on `x86_64` or `aarch64`; any other target is
  a compile error. Every mainline kernel feature up to 7.0 is assumed, and checked once at
  startup.
- Without `std` (`default-features = false`): `Clock` and `Timestamp` only, on any target.
- The `serde` feature reads a `Timestamp` from RFC 3339 text.
- The minimum supported Rust version is 1.100.

**Why only Linux 7.0 and later?** The platform is a scoping choice, not a limit of the idea. 0.1
uses no 7.0-only feature, and nothing in the `World` contract is specific to Linux. Supporting one
OS at one recent kernel lets worldports assume every feature up to it, with no per-feature probes,
fallback paths or per-OS branches, and keeps the work on the main ideas: the `World` contract and
its parts. Both limits may be relaxed once the design settles: older Linux kernels, and other
operating systems such as macOS and Windows, where the parts that have a natural equivalent (the
clock, files and environment) map directly. Requests for other platforms or older kernels will
not be taken up before 1.0.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
