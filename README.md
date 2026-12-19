# worldports

Every call a program makes to its machine, behind one value that a test can replace. The program calls
`w.fs()`, `w.clock()` and `w.net()` in place of `std` and the system calls. In production `w` is `Host`, the
real Linux machine; in a test it is any other world, and the program does not change.

> **Status: 0.4, experimental,** taken from GitHub. [devlib](https://github.com/serle/devlib) and
> [cleantest](https://github.com/serle/cleantest) build on it. Expect breaking changes in any 0.x release.

## Why it exists

worldports was born out of low-latency and high-performance computing, where one program drives files,
threads, sockets and `io_uring` beside GPUs, network cards and NVMe drives. The code that handles their
failures matters most, and it is tested least, because a test cannot make the machine fail when asked:

- The disk answers `EIO` to the one sync that makes a file durable. Do we still say "saved"?
- No quote has arrived for a minute. Must a test wait a minute to see what happens?
- Somewhere below us, a library reads the clock or opens a file. Can a test control that too?
- A run failed once, last night. Can it be made to fail again?

**What your program gains:**

- **The code you test is the code you ship.** A test changes one argument. There is no mock, and no trait of
  your own for the clock or the disk.
- **One place to stand, for every library.** A program and the libraries it uses take the same `w`, so one test
  controls the time, the files and the threads of them all.
- **Tests that do not share.** A test can have a clock and an environment of its own, with no process-wide
  variable to set and put back, so such tests run side by side.
- **Nothing to pay at run time.** `Host` is a type with no size, and most of its calls are the `std` or system
  call that they replace, inlined. Its locks and atomics are the same machine code as `std`'s.
- **Modern Linux, typed.** `io_uring`, AF_XDP, huge pages, NUMA, DMA maps, pidfds and signals as readable
  events come as safe types where they can be, with handles that close themselves. That is worth having before you
  write a single test.
- **No hidden waits.** A plain call never blocks on another party, and every wait has a
  [deadline](#guarantees). There is no runtime and no reactor: your loop decides when to look.

## Why it is possible

A program meets its machine only through calls. worldports has one method for each, so there is a place
between the program and the kernel where none was:

```text
   without a world                        with a world

   your program                           your program, generic over  W: World
     │  Instant::now()                      │  w.clock().now()
     │  std::fs::write(p, ..)               │  w.fs().write(p, ..)
     │  libc::mmap(..)                      │  w.os().mmap_anon(..)
     │                                      ▼
     │                                    enter(call) ──► the call ──► leave(call, how it ended)
     │                                      │
     │                                      └─► or refuse it: the call is not made, and fails as told
     ▼
   the machine, always                    the world decides who answers
```

The two hooks are the heart of it. `enter` is told of a call before it is made, and may refuse it; `leave` is
told how it ended. On `Host` they are empty. In another world they can record a call, count it, time it or make
it fail.

The next three sections use that place in three ways: to replace a part, to fail a call, and to forbid one.

## Replace a part

A feed is stale when no quote has arrived for a minute. The code is written once, with `Host` as the default,
so production never names it, and the test does not wait a minute:

```rust
use std::time::Duration;

use worldports::{Timestamp, prelude::*};
use worldports_host::{Host, ManualClock, parts};

/// Watches the SPX quote feed: stale once no quote has arrived for `limit`.
pub struct FeedWatch<W: World = Host> {
    w: W,
    last: Timestamp,
    limit: Duration,
}

impl<W: World> FeedWatch<W> {
    pub fn new(w: W, limit: Duration) -> Self {
        let last = w.clock().now();
        Self { w, last, limit }
    }

    pub fn quote_arrived(&mut self) {
        self.last = self.w.clock().now();
    }

    pub fn stale(&self) -> bool {
        self.w.clock().now().saturating_since(self.last) > self.limit
    }
}

// Production: the real machine.
let watch = FeedWatch::new(Host, Duration::from_secs(60));
assert!(!watch.stale());

// A test: the same code, in a world whose clock moves only when the test says.
let clock = ManualClock::at("2026-12-11T14:30:00Z");
let mut watch = FeedWatch::new(parts! { clock: clock.clone() }, Duration::from_secs(60));
clock.advance(Duration::from_secs(59));
assert!(!watch.stale());
clock.advance(Duration::from_secs(2));
assert!(watch.stale()); // a minute passed, and the test did not wait for it
watch.quote_arrived();
assert!(!watch.stale());
```

`parts!` takes a part by key (`clock`, `fs`, `os`, `net`, `threads`, …) and fills the rest with `Host`'s.

## Fail a call

Here the disk dies at the moment that matters. The files are real, every call but one is the real one, and
the program is the one that ships:

```rust
use std::{io, num::NonZeroI32, path::Path};

use worldports::{OpenOptions, Verdict, prelude::*};
use worldports_host::{Host, Observer, TypedCall, observed};

/// Saves the closing SPX level, and tells the desk how that went.
fn save_close<W: World>(w: &W, path: &Path, level: &str) -> String {
    let saved = (|| -> io::Result<()> {
        let file = w.fs().open(path, OpenOptions::new().write(true).create(true))?;
        w.fs().write_at(&file, level.as_bytes(), 0)?;
        w.fs().sync_all(&file)
    })();
    match saved {
        Ok(()) => format!("saved {level}"),
        Err(why) => format!("NOT saved: {why}"),
    }
}

/// A disk that fails every sync with `EIO`.
struct NoSync;
impl Observer for NoSync {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        match call.entry() {
            "fs.sync_all" => Verdict::Refuse(NonZeroI32::new(5).expect("EIO is 5")),
            _ => Verdict::Run,
        }
    }
}

let path = std::env::temp_dir().join(format!("spx-close-{}", std::process::id()));
assert_eq!(save_close(&Host, &path, "5912.25"), "saved 5912.25");

let w = observed! { observer: NoSync };
assert_eq!(save_close(&w, &path, "5913.00"), "NOT saved: Input/output error (os error 5)");
Host.fs().remove_file(&path).expect("removed");
```

A program makes many syncs. To fail one and leave the others alone, the library names it: `sites!` declares the
name, and `w.at(sites::SYNC_CLOSE).sync_data(&file)` makes the call under it. [Labelled calls and
faults](https://github.com/serle/worldports/blob/main/docs/guide/11-calls.md) has the whole story, and what to
do where the answer should be wrong and not an error, such as half a file.

`observed!` is for tests: it needs the feature `test_util` of `worldports-host`, as [below](#add-it).

## Forbid a call

Some code must not touch some part of the machine at all. A `Sandbox` is the real machine, except that it
panics at the calls you deny, and says which call it was:

```rust
use std::panic::catch_unwind;

use worldports::prelude::*;
use worldports_host::{Sandbox, parts};

let w = parts! { kernel: Sandbox::denying(&["fs", "net"]) };
assert!(w.os().page_size().get() >= 4096); // every other part is real

let denied = catch_unwind(|| w.fs().read_to_string("/etc/hostname")).unwrap_err();
assert_eq!(denied.downcast_ref::<String>().unwrap(), "sandboxed: fs.read_to_string(/etc/hostname)");
```

So a test can show that the pricing code opens no file, or that the hot path never unmaps memory
(`"os.munmap"`). It panics and does not return an error, so code that ignores errors cannot hide the call. A
misspelt name is refused, and so cannot make a sandbox that denies nothing.

The same seam serves outside tests. A kernel of your own under `Host::with_kernel` can keep a
[journal](https://github.com/serle/worldports/blob/main/docs/guide/01-worlds.md) of every system call that the
program makes, in order.

## The whole world

Those examples used the clock, the files and the system calls. The world has eleven such parts, and three kinds of
world can stand behind them:

```text
                       your program, generic over  W: World
                                       |
                  w.clock()  w.os()  w.fs()  w.net()  w.threads()  ...
                                       |
  +------------------------------------v-------------------------------------+
  |                                  World                                   |
  |                                                                          |
  |   Clock      Os           Fs     Net     Threads   Random                |
  |              +- Ring                                                     |
  |                 (io_uring)       Processes         Signals               |
  |                                                                          |
  |   and Env, Shm, Loader; the program's own Endpoint and Store             |
  +------------------^-----------------------^-----------------------^-------+
                     |                       |                       |
         +-----------+---------+   +---------+---------+   +---------+---------+
         | Host                |   | parts! { ... }    |   | a simulated world |
         | the real machine,   |   | Host, with the    |   | every call        |
         | zero-sized          |   | parts a test      |   | answered from a   |
         +---------------------+   | names replaced:   |   | model; seeded,    |
         | Kernel              |   | a ManualClock,    |   | faultable,        |
         | one method per      |   | an in-memory Fs   |   | replayable        |
         | system call: where  |   +-------------------+   +-------------------+
         | a test faults most  |
         +----------+----------+
                    |
         Linux 7.0+ and its devices: GPUs, RDMA NICs, DPUs, FPGAs, NVMe
```

## A contract, and one implementation of it

The two crates keep apart what a machine must answer and who answers:

| crate | what it holds | who needs it |
|---|---|---|
| `worldports` | **the contract:** the `World` trait, a trait for each part, and the types that pass through them. It makes no system call and links no C library | every library and program written against a world |
| `worldports-host` | **a ready-made implementation:** `Host`, the real Linux machine, with `parts!` and the helpers for tests | a program that wants it, once, at its root |

```text
   your libraries ──► worldports            traits and types
                          ▲
                          │ implement
          ┌───────────────┼───────────────────┐
   worldports-host     cleantest          a world of your own
   Host: ready made    SimWorld           another kernel layer, a recorder, a model
```

`worldports-host` is the reference, and it is optional. Every trait is open, so you can write one part and take
the rest from `Host`, or write a whole world and leave `worldports-host` out. The contract comes with its own
[conformance cases](https://github.com/serle/worldports/blob/main/docs/guide/17-conformance.md), which `Host`
passes, so a world of yours can be held to the same rules.

## Devices plug in at the loader

worldports covers the operating system as a process sees it: the kernel's interfaces, and the C runtime that
every process has. It knows no device and no vendor's library. What it has is two seams where a crate above
it plugs one in:

```text
   your program
        │
   a device layer, such as devlib
        │
        ├─ 1. open the library    w.loader().open(c"libcuda.so.1", ..)     is it on this machine?
        │                         w.loader().symbol(lib, c"cuInit")        has it this function?
        │
        └─ 2. call into it        enter ──► cuInit(0) ──► leave            what did it answer?
        │
        ▼
   Host:    the dynamic linker, and the vendor's library
   a test:  no library at all, or functions of the test's own, or a simulated card
```

1. **The loader** is a part of the world, like its files. A program asks it for a library and for the address
   of each function, so a test can answer "not here" on a machine that has a GPU, or hand out functions of
   its own on a machine that has none.
2. **A library's calls** are declared by the crate that binds it, each with the errors it can give. They then
   pass `enter` and `leave` just as a file's `write` does, so a test can watch them or make them fail.

Here is the first seam, with no GPU needed to run it:

```rust
use worldports::{LoadFlags, NoLoader, prelude::*};
use worldports_host::parts;

/// Where this machine prices its options.
fn pricer<W: World>(w: &W) -> &'static str {
    // SAFETY: libcuda is built to be loaded at run time, and nothing is called in it here.
    match unsafe { w.loader().open(c"libcuda.so.1", LoadFlags::standard()) } {
        Ok(_) => "the GPU",
        Err(_) => "the CPU",
    }
}

// A machine without the driver, whatever this one has.
assert_eq!(pricer(&parts! { loader: NoLoader }), "the CPU");
```

**[devlib](https://github.com/serle/devlib) is the reference implementation** of a device layer on these seams.
It binds CUDA, NVML, Vulkan, RDMA, DPDK, SPDK and libbpf, checks each library's version, and answers a missing
one with a typed error. Use it as it is, or read it to see how a library of your own is bound. The guide has
both seams in full: [the
loader](https://github.com/serle/worldports/blob/main/docs/guide/10-other-parts.md#3f-loader) and [a library's
own calls](https://github.com/serle/worldports/blob/main/docs/guide/11-calls.md#3h-a-librarys-own-calls).

## Where it ends

- **It sees only the calls made through it.** A library that calls `std` or the kernel by itself goes past the
  world. For your own code, `world-lint.toml` is a clippy list that flags every such call and names the one to
  use ([Staying in the
  world](https://github.com/serle/worldports/blob/main/docs/guide/12-staying-in-the-world.md)).
- **A `Sandbox` is a testing aid and not a security boundary,** for the same reason. Nor does it see a part's own
  work for another: with `"fs"` denied, spawning a process still searches `PATH`.
- **It is not a simulator.** It can move a clock, replace a part or fail a call. A machine that keeps its state,
  and replays a failing run with its threads in the same order, is a world such as cleantest's.
- **Your types carry a parameter.** `W: World` appears on everything that touches the machine.
- **It is for Linux 7.0 or later.** Elsewhere only `Clock` and `Timestamp` build ([platform](#platform)).

## Three repositories

Each answers one question, and knows nothing of the ones below it in this table:

| | Its question | What it holds | You depend on it |
|---|---|---|---|
| worldports | what can a program ask of a machine? | the `World` trait and its parts, and `Host`, the real machine | in production |
| [devlib](https://github.com/serle/devlib) | how does a program talk to a device? | typed calls to the device libraries, made through a world | in production, if you use devices |
| [cleantest](https://github.com/serle/cleantest) | what if the machine answered differently? | a simulated machine with simulated cards, its faults, and the order of its threads | in tests only |

```text
                     your program
                      │        │
                      │        ▼
                      │      devlib          typed calls to the libraries that drive devices
                      ▼        ▼
                     worldports              what may be asked of a machine: the `World` trait
                      ▲        ▲
                      │        │             who answers
          production  │        │  tests
                    Host     cleantest
               real kernel,  simulated machine,
               real cards    simulated cards
```

## Add it

Take 0.4 from GitHub; your `Cargo.lock` holds the commit:

```toml
[dependencies]
worldports = { git = "https://github.com/serle/worldports" }
worldports-host = { git = "https://github.com/serle/worldports" }

[dev-dependencies]
worldports-host = { git = "https://github.com/serle/worldports", features = ["test_util"] }
```

## Guarantees

- **Plain calls never block.** A call that waits on another party (a peer, a child, another
  thread) answers at once, with `Ok(None)` for "nothing yet", even on a blocking socket a library
  handed over. Disk reads and syncs are not waits, and may block for the device.
- **`_by` forms keep their deadlines.** Each waits until a `Timestamp` on the world's own clock,
  and a deadline reached is `None`, never an error. Under a `ManualClock` or a simulator, the
  deadline is the test's.
- **Handles are fork-safe.** The poller, the ring, signal subscriptions, children and thread
  handles answer `Forked` in a forked child, and their drop leaves the parent's resource alone.
- **The contract is checkable.** `worldports::conformance` holds one case per rule, so any world
  checks itself against the cases `Host` passes.

## Platform

Linux 7.0 or later, on x86-64 or AArch64; any other target is a compile error. `Host::checked()`
checks the running kernel once at startup. Code on a device's own processor (a BlueField DPU's Arm
cores, Linux 6.8) starts with `Host::checked_on`, and the calls above its floor say so. Without its
`std` feature, `worldports` builds `Clock` and `Timestamp` on any target. The minimum supported
Rust version is 1.100.

## The guide

[The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) teaches the world
area by area: each chapter starts from the problem its area solves, draws the mechanism, and ends
with short compiled examples, the guarantees and limits, and a checklist. It assumes Rust and
nothing else.

**Start here:**

- **Evaluating worldports:** [00](https://github.com/serle/worldports/blob/main/docs/guide/00-overview.md), [01](https://github.com/serle/worldports/blob/main/docs/guide/01-worlds.md) and [02](https://github.com/serle/worldports/blob/main/docs/guide/02-waiting.md), then the guarantees and limits of the chapter for your area.
- **Writing code against `World`:** 00 to 03 in order, then the chapter for each part your code touches, and [11](https://github.com/serle/worldports/blob/main/docs/guide/11-calls.md) to fault one call in a test.
- **Writing a world or a simulator:** 01 to 03, then [13](https://github.com/serle/worldports/blob/main/docs/guide/13-threads.md) to [17](https://github.com/serle/worldports/blob/main/docs/guide/17-conformance.md).

The [index](https://github.com/serle/worldports/blob/main/docs/guide/README.md) lists all twenty chapters.

## Roadmap

Async support is coming. What is here now is the sans-IO, caller-driven base: plain calls that never block,
`_by` forms with deadlines, the epoll poller and the `io_uring` ring, which is what an executor
builds on. An async face over the same worlds comes in a later release.

## Links

- API documentation: `cargo doc --open` in this repository
- [The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md)
- What changed: [CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md)
- Contributing: run `cargo xtask ci` before a change; `cargo xtask` lists the lanes.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
