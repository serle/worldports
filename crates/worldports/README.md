# worldports

One value, `World`, that carries every port from a program to the outside world: the real one in
production, at zero cost, and any substitute in a test.

A program that reads the time, files or environment variables directly cannot be tested at its
edges: a test cannot stop the clock, or hand it a different environment. worldports puts every
such door behind one value. The program stores a `W: World` at its root, with the real world as the
default, and calls `w.clock()`, `w.fs()` and `w.env()` instead of `std::time`, `std::fs` and
`std::env`. In production that value is `Host`, which is zero-sized and whose calls are the direct
ones, inlined. In a test it is the real world with any part replaced.

**Who this is for**

- You write a program or a library and want to test how it handles time, files and its
  environment: [Part 1](#part-1-using-a-world).
- You write a test double, or a simulator that answers a whole world:
  [Part 2](#part-2-implementing-a-world).

## Part 1: using a world

### The shortest complete program

**What it does:** a library that reads the last SPX (S&P 500 index) quote a feed handler wrote to
disk, and says how old it is; then a test that moves the clock by hand.
**Use this when:** your code reads the time, a file or an environment variable.

```rust,test_harness
use std::{io, path::PathBuf, time::Duration};

use worldports::{Clock, Env, Fs, Host, Timestamp, World};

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

    use worldports::{Env, ManualClock, parts};

    use super::QuoteReader;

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
        let dir = std::env::temp_dir().join(format!("spx-quotes-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("spx.last"), "2026-12-09T14:30:00Z 6050.25 6050.50\n")?;

        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let reader = QuoteReader::in_world(parts! { clock: clock.clone(), env: FeedDir(dir) });

        clock.advance(Duration::from_secs(90));
        assert_eq!(reader.last()?, ("6050.25 6050.50".to_owned(), Duration::from_secs(90)));
        Ok(())
    }
}
```

Production writes `QuoteReader::new()` and never names a world: `QuoteReader` means
`QuoteReader<Host>`. The terms, in the order they appear:

- **`World`** is the trait of a world. Its **parts** are the drawers it hands out, one per kind of
  door: `clock()`, `fs()` and `env()`, each with its own trait (`Clock`, `Fs`, `Env`).
- **`Host`** is the production world, both a type and a constant of the same name. It is
  zero-sized, and each of its parts is the direct call: `w.fs().read_to_string(p)` on `Host` is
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
| `clock` | a `Clock` that is also a `ClockSpawn` (starts threads) | `SystemClock`, the real clock |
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
threads can see it start. On the real clock it is `std::thread::spawn`.

### What this release contains

0.1 is the first part of a larger design; its names and shape are the final ones.

| In 0.1 | Later |
|---|---|
| `World` with `clock`, `fs`, `env` and the kernel check | system calls, shared memory, the dynamic loader, network endpoints and data stores as parts |
| `Fs` whole-file calls: `read`, `read_to_string`, `write`, `read_dir`, `metadata`, `create_dir_all`, `remove_file`, `rename` | file handles, directory descriptors, durability (`sync_all`) and locks |
| `Clock`, `ClockSpawn`, `ProcessClock`, `SystemClock`, `ManualClock`, `Timestamp` | a tokio clock; labelled call sites a simulator can fail one at a time |
| `Host`, `Parts`, `parts!`, `KernelVersion`, `KernelTooOld` | |

A program written against 0.1 keeps compiling as parts are added. A type that *implements* a part
may need new methods at each 0.x release (Part 2).

### Why one value for every door

| Approach | What it leaves open |
|---|---|
| **Per-call mocks** ([mockall](https://docs.rs/mockall)) | the program still needs a trait to mock; a test of a 40-call recovery path is 40 expectations; nothing covers time, files and system calls as a whole |
| **A trait per dependency, by hand** | every crate invents a slightly different `Clock` trait; two libraries in one program cannot share one fake clock |
| **Global failpoints** ([fail](https://docs.rs/fail)) | the configuration is process-wide, so tests that run in parallel interfere; a failpoint injects a fault but does not control time or answer a read |
| **Simulation runtimes** ([turmoil](https://docs.rs/turmoil), [madsim](https://docs.rs/madsim)) | they replace a runtime the program must already use; files, environment and raw system calls stay outside the simulation |
| **Capabilities** ([cap-std](https://docs.rs/cap-std)) | the aim is security, which files a program may touch; a test can hand over a different directory but cannot move time |

worldports gives a program one value for every door, so every library it calls can take the same
`w` and one test controls all of them. On `Host` it costs nothing: `Host` and its parts are
zero-sized, every part method is `#[inline]`, and monomorphisation turns `w.fs().read(p)` into
`std::fs::read(p)`.

## Part 2: implementing a world

`World` and every part trait are open: any crate may implement them. A test double replaces one
part; a deterministic simulator implements the whole world, answering every call from a model.

- **A part** implements its trait (`Clock` and `ClockSpawn`, `Fs`, `Env`) and is `Clone + Send +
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

use worldports::{Env, ManualClock, StdFs, World};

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
simply required: it never breaks a caller, and it breaks an implementor at the next minor
version, which the CHANGELOG names.

## Platform

- With the default `std` feature: Linux 7.0 or later, on `x86_64` or `aarch64`; any other target is
  a compile error. Every mainline kernel feature up to 7.0 is assumed, and checked once at
  startup.
- Without `std` (`default-features = false`): `Clock` and `Timestamp` only, on any target.
- The `serde` feature reads a `Timestamp` from RFC 3339 text.
- The minimum supported Rust version is 1.100.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
