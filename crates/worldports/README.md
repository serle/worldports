# worldports

The `World` contract: one trait that carries every door from a program to the outside world (its
clock, system calls, files, network, threads, randomness, child processes, signals, environment,
shared memory and dynamic loader), so the same program runs on the real system in production and
on any substitute in a test. For [Linux 7.0 or later](#platform), on `x86_64` and `aarch64`;
`Clock` and `Timestamp` alone build on any target, without `std`.

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0. If you depend on it now, pin an exact
> commit (`rev = ".."` beside `git`).

New to worldports? [The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) teaches the world area by area, from the problem each part
solves to a short, compiled example of it.

A program that reads the time, files or environment, or maps memory, directly cannot be tested at
its edges: a test cannot stop the clock, fail one `fsync` or hand it a machine with two NUMA
nodes. worldports puts every such door behind one value. The program stores a `W: World` at its
root and calls `w.clock()`, `w.fs()`, `w.os()` instead of `std::time`, `std::fs` and `libc`.

> **What worldports is, and is not.**
>
> worldports **is** the contract: the `World` trait, its parts' traits (`Clock`, `Os`, `Fs`,
> `Net`, `Threads`, `Random`, `Processes`, `Signals`, `Env`, `Shm`, `Loader`), and the value
> types they pass. It makes no system call, links no libc,
> and holds no implementation.
>
> worldports **is not** the real world. That is
> [worldports-host](https://github.com/serle/worldports/tree/main/crates/worldports-host), one implementation of the contract: `Host`,
> the production world, and the helpers a test uses to replace one of its parts. It is also not a
> test framework, a mocking library or a simulator. Those are built *on* the contract: anything
> that implements `World` stands in for the real world, and a program written against `World`
> runs unchanged on whichever world it is given.

**Who this is for**

- You write a program or a library and want to test how it meets the outside world:
  [Part 1](#part-1-using-a-world).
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

- **Zero cost in production.** The production world, `worldports_host::Host`, is zero-sized, and
  most of its calls are the `std` or system call they replace, inlined: on `Host`,
  `w.fs().read(p)` is `std::fs::read(p)`. Its README lists the few calls that differ.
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

### Built for heterogeneous hosts

The host worldports targets is a heterogeneous-compute machine with a mix of attached hardware:
GPUs, RDMA NICs, DPUs, FPGAs and NVMe drives. That is why the surface is wide. Beside the clock,
files and sockets, the world carries the doors such code uses: interface and device facts (RDMA,
ethtool, DCB, a NIC's PHC), an `io_uring` ring with NVMe passthrough, `CpuFeature` sets for x86-64
and AArch64, `LibraryFd` for a vendor library's own descriptor, and the device floor
(`DeviceFloor::BLUEFIELD`) for code on a DPU's Arm cores. A device layer with discovery,
lifecycles and typed handles for GPUs, NICs, DPUs and FPGAs builds on worldports and is coming
separately.

```text
          your program, generic over  W: World
                          |
  +-----------------------v--------------------------+
  | World: Clock  Os (+ Ring)  Fs  Net  Threads      |
  |        Random  Processes  Signals                |
  |        Env  Shm  Loader  Endpoint  Store         |
  +------^-------------------^-------------------^---+
         |                   |                   |
   Host (real Linux,    parts! { .. }       a simulated
   over a Kernel)       Host, some parts    world
                        replaced
```

## Part 1: using a world

### The shortest complete program

**What it does:** a library that reads the last SPX (S&P 500 index) quote a feed handler wrote to
disk, and says how old it is; then a test that moves the clock by hand.
**Use this when:** your code reads the time, a file or an environment variable.

It takes two dependencies: the contract, and the implementation production runs on.

```toml
[dependencies]
worldports = { git = "https://github.com/serle/worldports" }
worldports-host = { git = "https://github.com/serle/worldports" }
```

```rust,test_harness
use std::{io, path::PathBuf, time::Duration};

use worldports::{WallClockId, WallTime, prelude::*};
use worldports_host::Host;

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

    /// Returns the last quote and its age by the wall clock.
    pub fn last(&self) -> io::Result<(String, Duration)> {
        let text = self.w.fs().read_to_string(self.path())?;
        let (stamp, quote) = text.trim_end().split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let at: WallTime = stamp.parse().map_err(|_| io::ErrorKind::InvalidData)?; // another process's wall time
        Ok((quote.to_owned(), self.w.os().clock_gettime(WallClockId::Realtime).saturating_since(at)))
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, path::PathBuf, time::Duration};

    use worldports::{Scheduled, WallClockId, prelude::*};
    use worldports_host::{Host, parts};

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

    /// Its reads never block, so any `Threads` schedules it.
    impl<T: Threads> Scheduled<T> for FeedDir {}

    impl Env for FeedDir {
        fn args_os(&self) -> Vec<OsString> {
            Vec::new()
        }
        fn var_os(&self, key: &str) -> Option<OsString> {
            (key == "SPX_FEED_DIR").then(|| self.0.clone().into())
        }
        fn vars(&self) -> Vec<(OsString, OsString)> {
            vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
        }
    }

    #[test]
    fn a_quote_ages_by_the_wall_clock() -> std::io::Result<()> {
        let dir = TempDir(std::env::temp_dir().join(format!("spx-quotes-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0)?;
        let reader = QuoteReader::in_world(parts! { env: FeedDir(dir.0.clone()) });
        let stamp = Host.os().clock_gettime(WallClockId::Realtime) - Duration::from_secs(90);
        std::fs::write(dir.0.join("spx.last"), format!("{stamp} 6050.25 6050.50\n"))?;

        let (quote, age) = reader.last()?;
        assert_eq!(quote, "6050.25 6050.50");
        assert!((Duration::from_secs(90)..Duration::from_secs(95)).contains(&age), "{age:?}");
        Ok(())
    }
}
```


Production writes `QuoteReader::new()` and never names a world: `QuoteReader` means
`QuoteReader<Host>`. The terms, in the order they appear:

- **`worldports::prelude`** brings the parts' traits into scope (`World`, `Clock`, `Fs`, `Env`,
  `Os`, …), so their methods can be called. It holds traits only.
- **`World`** is the trait of a world. Its **parts** are the drawers it hands out, one per kind of
  door, each with its own trait: `clock()` (`Clock`), `os()` (`Os`), `fs()` (`Fs`), `net()`
  (`Net`), `threads()` (`Threads`), `random()` (`Random`), `processes()` (`Processes`),
  `signals()` (`Signals`), `env()` (`Env`), `shm()` (`Shm`) and `loader()` (`Loader`); the table
  below lists them.
- **`Host`** (from worldports-host) is the production world: zero-sized, its parts thin calls over
  `std` and the system calls.
- **`parts!`** and **`ManualClock`** (also worldports-host) compose a world from the parts a test
  names, filling the rest with `Host`'s, and give it a clock that moves only when the test says.

Only the contract is in the program's signatures: a library written this way runs on any world,
and only the program's `main` (through the default) names the real one.

### The parts

| Part | Trait | What it covers |
|---|---|---|
| `clock()` | `Clock` | the time, sleeps and deadlines, and the cycle counter |
| `fs()` | `Fs` | whole files, file handles, positional and per-call-flagged I/O, directory descriptors, durability and writeback, renames without overwrite, file times, attributes and flags, encryption facts, locks, extended attributes |
| `env()` | `Env` | environment variables, read only |
| `os()` | `Os` | mappings and huge pages, memory policy, memfds and seals, descriptors, the process's own identity, limits, scheduling, futex waits and polls, a readiness poller, a completion ring with its slots, fixed files, operations and completions, NVMe passthrough, device facts, dma-bufs with their fences, DRM syncobjs, the requests and registers of a device handed to user space (VFIO, IOMMUFD, DFL), and fork detection |
| `net()` | `Net` | TCP, UDP and Unix sockets, the bytes and descriptors they carry, their options and facts, AF_XDP, device-memory TCP, what a card offers, and readiness |
| `processes()` | `Processes` | programs started as child processes, worker processes, their pipes and how they ended, the process's own standard input, and `exit` |
| `signals()` | `Signals` | subscribing to a signal as a descriptor a wait can hold, and sending signals to a child, a process, a group or an own thread; the thread's mask and a program's own actions |
| `shm()` | `Shm` | named shared-memory regions |
| `loader()` | `Loader` | `dlopen`, symbols, and what an address belongs to |
| `random()` | `Random` | the kernel's randomness, and reproducible streams drawn from a seed |
| `threads()` | `Threads` | starting and joining threads, parking, the atomics, and a mutex, condition variable and barrier whose every wait has a deadline |
| `endpoint(port, addr)`, `store(table, url)` | `Endpoint`, `Store` | the program's own network services and data stores, described by its `Port` and `Table` types |

A part's resources (a `File`, a memfd, a mapping) belong to the part that made them, and cross to
another part only where the world says so. Every world lets a file or a memfd go to the parts that
can use it (`w.os().mmap_file(&file, ..)`, `w.fs().set_len(&memfd, ..)`), so program code needs no
extra bounds:

```rust
use worldports::{MapFlags, MemfdFlags, Prot, prelude::*};

/// Makes a 4 KiB order book in a memfd, mapped shared: on any world.
fn book<W: World>(w: &W) -> std::io::Result<usize> {
    let fd = w.os().memfd_create(c"book", MemfdFlags::CLOEXEC)?;
    w.fs().set_len(&fd, 4096)?; // a memfd is a file to the files part
    let map = w.os().mmap_file(&fd, 0, 4096, Prot::READ_WRITE, MapFlags::SHARED)?;
    Ok(map.len())
}

assert_eq!(book(&worldports_host::Host)?, 4096);
# Ok::<(), std::io::Error>(())
```

Each type a part returns has an alias by world, so a struct names what it holds without spelling
out the part: `FileOf<W>`, `DirOf<W>`, `FdOf<W>`, `MappingOf<W>`, `RegionOf<W>`, `PollerOf<W>`,
`RingOf<W>`, `TcpOf<W>`, `ChildOf<W>`, `MutexOf<W, T>`, `ForkGuardOf<W>` and the rest.

### Detecting a fork

**What it does:** keeps a value from being used in a child process that forked from its owner.
**Use this when:** a library holds a resource (a thread, a lock, a device handle) that does not
survive `fork`.

```rust
use worldports::{ChildSafe, Forked, prelude::*};

/// A book of resting SPX orders, which a forked child must not touch.
struct OrderBook {
    best_bid: f64,
}

fn best_bid<W: World>(w: &W) -> Result<f64, Forked> {
    let book = ChildSafe::new(w.os().fork_guard(), OrderBook { best_bid: 6050.25 });
    Ok(book.get()?.best_bid) // `Err(Forked)` in a child, where the value is never dropped
}

assert_eq!(best_bid(&worldports_host::Host), Ok(6050.25));
```

### Running a program and starting a worker

**What it does:** runs a program, or a function of this program, in a child process, with the
streams, environment and descriptors the caller gives it, and reports how it ended.
**Use this when:** work must run in a process of its own (another program, a crash to contain, a
fresh address space), started safely from a program with many threads.

A `Command` is plain data: the program (found on `PATH` when it has no `/`), its arguments, its
environment, directory, streams (`Stdio::Inherit`, `Null` or `Pipe`), process group and a
parent-death signal. `w.processes().spawn(&cmd, &pass)` starts it and answers the child and the
parent's ends of its pipes; each `ChildFd` in `pass` is found by the child at its number. A pipe is
read and written with the waiting rule: `read` answers `Ok(None)` for "nothing yet", `read_by`
waits until a deadline. `wait_by` answers the child's `ExitStatus`, and a child dropped while it
runs is killed and reaped within the command's `drop_within`.

```rust
use std::{io, time::Duration};

use worldports::{ChildOf, Command, ExitStatus, Processes, Stdio, prelude::*};

/// Runs `true`, and answers how it ended.
fn ends<W: World>(w: &W) -> io::Result<Option<ExitStatus>> {
    let mut cmd = Command::new("true");
    cmd.stdout = Stdio::Null;
    let (child, _pipes): (ChildOf<W>, _) = w.processes().spawn(&cmd, &[])?;
    w.processes().wait_by(&child, w.clock().now() + Duration::from_secs(5))
}

assert_eq!(ends(&worldports_host::Host)?, Some(ExitStatus::Exited(0)));
# Ok::<(), io::Error>(())
```

A worker runs a function of this program instead. Its program is a type that implements
`WorkerMain`, whose `main` is the worker's entry, given the world it names and what the request
carried. `w.processes().fork_worker_by::<Quote>(&req, deadline)` starts it: no value of `Quote` is
made, here or in the worker, so nothing crosses but the request's bytes and descriptors. A closure
is not a type a program can name, so it is refused when it is compiled.

```rust
use std::time::Duration;

use worldports::{Processes, WorkerError, WorkerMain, WorkerRequest, WorkerStart, prelude::*};
use worldports_host::{Host, LibcProcesses};

/// Prints the symbol it was given.
struct Quote;

impl WorkerMain<LibcProcesses> for Quote {
    type World = Host;
    fn main(_w: &Host, start: WorkerStart<LibcProcesses>) {
        println!("{} 6050.25", String::from_utf8_lossy(start.data()));
    }
}

let soon = Host.clock().now() + Duration::from_secs(5);
let started = Host.processes().fork_worker_by::<Quote>(&WorkerRequest::new(b"SPX"), soon);
// This program placed no fork server (`worldports_host::enable_workers!`): nothing ran.
assert!(matches!(started, Err(WorkerError::Unavailable(_))));
```

A world that starts no worker answers `WorkerError::Unavailable`, and `may_have_run()` says
whether the worker may have run.

### Learning that a signal arrived

**What it does:** turns a signal (`SIGTERM`, `SIGHUP`) into a *subscription*, a descriptor that
becomes readable each time the signal arrives, so a signal is one more thing one wait can hold.
**Use this when:** the program must notice a signal without ending, such as the operator's
`SIGTERM` at the end of the day.

`w.signals().subscribe(sig)` takes the signal over: it no longer ends the program. `recv` answers
how many deliveries arrived since the last take, at least one, or `Ok(None)`; `recv_by` waits
until a deadline. Signals coalesce, so a program treats a count as "at least once". Every
subscription to a signal sees every delivery.

```rust
use std::{io, time::Duration};

use worldports::{Signal, Signals, prelude::*};

/// Waits up to a second for a stop request while the SPX book is flushed.
fn stop_requested<W: World>(w: &W) -> io::Result<bool> {
    let term = w.signals().subscribe(Signal::USR2)?;
    w.signals().raise(Signal::USR2)?; // the operator's request, sent by the program itself here
    Ok(w.signals().recv_by(&term, w.clock().now() + Duration::from_secs(1))?.is_some())
}

assert!(stop_requested(&worldports_host::Host)?);
# Ok::<(), io::Error>(())
```

A child is signalled through its own descriptor, `pidfd_send_signal(&child, sig)`, which cannot
reach a process that took the child's number after it ended; `kill`, `killpg` and `tgkill` take a
`Pid`, a `Pgid` and a `Tid`.

### Labelling a call

**What it does:** gives one call a stable name, a *site*, so a test can fail that call and no
other: the `fsync` that makes the quote file durable, not the one in the log rotation.
**Use this when:** a test must fault or count a particular call, or stop the program at a
particular line.

`sites!` declares a library's sites, each a call of a part (`quotes.save: fs.sync_all`) or a
*point*, a line where the library calls nothing but a test may stop it. `w.at(site)` is the world
seen through one site: it has only the call the site was declared for.

```rust
use std::{fs::File, io};

use worldports::{FileOf, prelude::*};

worldports::sites! {
    quotes.save: fs.sync_all,
    quotes.published: point,
}

/// Makes the SPX quote file durable, then marks it published.
fn publish<W: World>(w: &W, file: &FileOf<W>) -> io::Result<()> {
    w.at(sites::SAVE).sync_all(file)?; // the call `fs.sync_all`, labelled `quotes.save`
    w.at(sites::PUBLISHED).reach(); // a place where a test may stop the program
    Ok(())
}

let file = File::create(std::env::temp_dir().join(format!("spx-{}.last", std::process::id())))?;
publish(&worldports_host::Host, &file)?;
assert_eq!(sites::TABLE.rows(), [("quotes.save", "fs.sync_all"), ("quotes.published", "point")]);
# Ok::<(), io::Error>(())
```

On `Host` a label costs nothing: `w.at(sites::SAVE).sync_all(file)` compiles to `fsync`. A
simulator's world is told `enter_site("quotes.save", "fs.sync_all")` before the call, and can
fail it. A site of an `unsafe` call (`quotes.cuda: loader.open`) gives an `unsafe` view, with the
part method's own `# Safety`. A misspelt call is refused where it is written:

```text
error: `fsync` is not a call of fs; its calls: open, read, read_to_string, write, …
 --> src/lib.rs:2:21
  |
2 |     quotes.save: fs.fsync,
  |                     ^^^^^
```

`sites!` is behind the default feature `macros`; a library that labels nothing can turn it off
and build without worldports-macros.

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

### Keeping code inside the world

A call that goes around `w` (`Instant::now()`, `std::fs::read`, `libc::getpid`) still works, but no
test controls it. The package ships `world-lint.toml`: clippy's `disallowed-methods`,
`disallowed-types` and `disallowed-macros` lists for every such call, generated from the table of
raw calls worldports makes, each with the door that replaces it as its reason. Merge its keys into
the `clippy.toml` of a crate whose code must stay inside the world:

```text
warning: use of a disallowed method `std::thread::sleep`
  = note: a sleep: `clock.sleep_by(deadline)`
```

A path for a crate the program does not use (`rand`, `tokio`) is marked `allow-invalid`, so the
list needs no editing.

## Part 2: implementing a world

`World` and every part trait are open: any crate may implement them. A test double replaces one
part; a deterministic simulator implements the whole world and answers every call from a model.

- **A part** implements its trait and is `Clone + Send + Sync`: it is its own handle, so a part
  that keeps state shares it behind an `Arc`.
- **A part is `Scheduled` by the world's `Threads`.** Each of `World`'s associated types carries
  `+ Scheduled<Self::Threads>`, so a part that blocks a thread in the kernel never sits beside a
  simulated `Threads`, nor a simulated part beside real threads. A part that never blocks is
  scheduled by every `Threads`: `impl<T: Threads> Scheduled<T> for MapEnv {}`.
- **A stand-in** for each part a world does not have: `NoFs`, `NoEnv`, `NoOs`, `NoNet`, `NoShm`,
  `NoLoader`, `NoRandom`, `NoThreads`, `NoProcesses` and `NoSignals`, each refusing every call that can fail with
  `Unsupported` and answering empty where a call cannot fail; their resources are `Never`. A simulated
  world whose threads take turns has `ScheduledOs` in place of `NoOs`: its waits block in the
  scheduler.
- **Every call that can fail has a default** that answers `ErrorKind::Unsupported`, so a double
  implements only the calls its tests reach. The calls that cannot fail are required: process
  identity, futex waits and wakes, and the fork guard.
- **A part's resources** are its own types. Its `Descriptor<'a>` (from `Descriptors`) is what it
  reads from a resource, and each resource says what it is to each part with `AsDescriptor<P>`.
  A world's bounds state which resources cross between its parts.
- **The values a part returns** have public constructors (`Metadata::new`, `Library::new`,
  `Pid::from_raw`, `FdsTruncated::new`, …) and, where they are plain records, public fields.
- **A part that forwards to another part makes what it forwards its own:** the descriptors of an
  `Ok`, and the cut a `recv_fds` error carries, which a caller downcasts to by the world's own
  `FdsTruncated<ReceivedFdOf<W>>`: `inner.recv_fds(..).map_err(|e| FdsTruncated::rewrap(e, Mine))`.
  Forwarded unchanged, it still holds the inner part's type and every caller's downcast misses
  it; `conformance::fds_truncation` checks it.
- **A loader is an `unsafe impl`:** a program calls the addresses its lookups answer, so a loader
  promises each is that name's real definition, at its declared type and ABI (`Loader`'s
  `# Safety`), and answers `None` where it has none.
- **A loader's tokens carry its issuer**, one `Issuer::fresh()` per loader (`Loader::issuer`),
  and a loader answers only the tokens it handed out. Its answers describe one link map: the `# Coherence` rules on
  `Loader` say how the answers of different calls agree.
- **A world** names its parts as associated types and hands them out: `clock()` by value (clones
  share one timeline), the others by reference. `check_kernel` answers `Ok` unless the world
  overrides it; a simulator checks the kernel it declares with `KernelVersion::check_release`.
- **The site hooks are the world's,** not the parts': `enter_site`, `leave_site` and
  `reach_point` default to doing nothing, and a simulator overrides them on its `World` to see
  each call a program labels (`w.at(sites::SAVE).sync_all(&file)`).
- **The site tables** of every library a test links are `Sites::linked()`, each row
  `(site, call entry)`, when the feature `site_tables` is on: a simulator turns it on in its own
  dependency on worldports, and checks that a fault it is given names a declared site. A
  program's release build never turns it on, so it links no table and no site name.
  `Sites::linked()` panics for the whole binary when two modules declare one name;
  `Sites::tables()` returns the same tables unchecked, for a simulator that refuses only the
  test naming the clashing site (`Sites::check`). `LibraryCalls` has the same pair.

A part, with nothing but the contract:

```rust
use std::{
    collections::BTreeMap,
    ffi::OsString,
    sync::{Arc, Mutex},
};

use worldports::{Env, Scheduled, Threads};

/// An environment a test fills: its variables, shared by every clone.
#[derive(Clone, Default)]
struct MapEnv(Arc<Mutex<BTreeMap<String, String>>>);

/// Its reads never block, so any `Threads` schedules it.
impl<T: Threads> Scheduled<T> for MapEnv {}

impl Env for MapEnv {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.0.lock().expect("never poisoned").get(key).map(OsString::from)
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.0.lock().expect("never poisoned").iter().map(|(k, v)| (k.into(), v.into())).collect()
    }
}

let env = MapEnv::default();
env.0.lock().expect("never poisoned").insert("SPX_FEED_DIR".into(), "/srv/feeds".into());
assert_eq!(env.var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
assert_eq!(env.temp_dir(), std::path::PathBuf::from("/tmp"));
```

A whole world built the same way, from the contract alone, is the repository's `outside`
fixture: a hand-moved clock, one thread (`NoThreads`), seeded randomness, files, memfds and
shared memory in memory, anonymous memory on the heap, no network, and a journal of the labelled
calls. It answers alike with `Host` on the clock, the whole-file calls, the environment, a file
made durable with its directory, a memfd sized through the files part, anonymous memory,
shared regions, and a loader holding the main program alone. It does not run the calls that
need a real kernel (processes, scheduling, sockets, devices), or the cases that load a real
library.

**Versioning.** worldports stays 0.x while its interface is shaped. A call added to a part comes
with a default where it can fail, so most additions need nothing from an implementor; the
CHANGELOG names every one that does.

## Guarantees

- **Plain calls never block.** A call that could wait answers at once, `Ok(None)` for "nothing
  yet"; its `_by(deadline)` form waits until a `Timestamp` on the world's clock, and a deadline
  reached is `None`, never an error.
- **Handles are fork-safe.** A poller, a ring, a signal subscription, a child and a thread handle
  answer `Forked` in a forked child, and their drop there leaves the parent's resource alone.
- **The conformance suite.** `conformance` (with `std`) holds one function per rule for every
  part, written against the contract alone, so any world checks itself against the cases the
  reference implementation passes; `conformance::Simulator` is the seam for a simulator's own
  cases.
- **The world-lint list,** `world-lint.toml`, above.

## Platform

- With the default `std` feature: Linux 7.0 or later, on `x86_64` or `aarch64`; any other target is
  a compile error. Every mainline kernel feature up to 7.0 is assumed; the production world checks
  the running kernel once at startup.
- The device floor: code on a device's own processor, whose vendor kernel is older (a BlueField
  DPU's Arm cores, Linux 6.8: `DeviceFloor::BLUEFIELD`), declares that floor; each call that needs
  a newer kernel answers `Unsupported` carrying `BelowFloor`, or takes its stated fallback.
- Without `std` (`default-features = false`): `Clock` and `Timestamp` only, on any target.
- The `serde` feature reads a `WallTime` from RFC 3339 text, and a `Command` and a `RingConfig`
  from their YAML forms.
- The `macros` feature (default) brings `sites!`, through the companion crate
  `worldports-macros`; `site_tables` (off) links every `sites!` table for a simulator.
- The minimum supported Rust version is 1.100.

**Why only Linux 7.0 and later?** The platform is a scoping choice, not a limit of the idea. Nothing in
the `World` contract needs a 7.0-only feature. Supporting one
OS at one recent kernel lets worldports assume every feature up to it, with no per-feature probes,
fallback paths or per-OS branches, and keeps the work on the main ideas: the `World` contract and
its parts. Both limits may be relaxed once the design settles: older Linux kernels, and other
operating systems such as macOS and Windows, where the parts that have a natural equivalent (the
clock, files and environment) map directly. Requests for other platforms or older kernels will
not be taken up before 1.0.

## Roadmap

Async support is coming. What is here now is the sans-IO, caller-driven base: plain calls that never block,
`_by` forms with deadlines, the epoll poller and the `io_uring` ring. An async face over the same
worlds comes in a later release.

## Links

API documentation: `cargo doc -p worldports --open` ·
[worldports-host](https://github.com/serle/worldports/tree/main/crates/worldports-host), the reference implementation ·
[the guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) ·
[CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md)

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
