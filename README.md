# worldports

Make the outside world a value. A program stores one `W: World` at its root and calls its parts
(`w.clock()`, `w.fs()`, `w.net()`, `w.os()`, …) instead of `std` and the system calls. In
production `W` is `Host`, the real Linux machine at zero cost; in a test it is any other world,
and the program does not change.

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0.

## Why

Code that touches the operating system is hard to test deterministically. Time moves on its own,
the disk and the network answer whatever the machine says, and the paths that matter most when
things go wrong (an `fsync` that fails, a peer that resets, a signal mid-save, a missing device)
cannot be reached from a unit test. So the code that handles failure is the code least tested.

worldports puts every one of those doors behind one value, the world, so a test can stand in for
any of them, fault a single call, and, with a deterministic simulator, replay a failing run
exactly. That holds for an ordinary service that reads files, talks to peers and runs threads.
It also reaches as far as a heterogeneous-compute host needs (memory maps and pinning,
`io_uring`, device facts, vendor libraries' descriptors), which is the machine it was built
for.

Its scope is the operating system as a process sees it: the kernel's interfaces, and the C
runtime every process already has. It knows no other library, none of its functions and none
of its types; loading a library and recording a call into one are mechanisms that hold for any
library, and they are how a crate above worldports makes a library's calls world calls.

## The world, in one picture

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

The contract (`World` and its parts' traits) is the crate `worldports`; it makes no system call.
`Host`, `parts!` and the `Kernel` seam are the crate `worldports-host`. A simulated world is
anyone's: every trait is open.

## Usage

```toml
[dependencies]
worldports = "0.3"
worldports-host = "0.3"
```

This branch is 0.4 in development, not on crates.io yet, and its calls still change. To build on it
as it is, take both crates from here, and let your `Cargo.lock` hold the commit:

```toml
[dependencies]
worldports = { git = "https://github.com/serle/worldports" }
worldports-host = { git = "https://github.com/serle/worldports" }
```

Write the code once, generic over the world, with `Host` as the default so production never
names it:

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

`parts!` takes a part by key (`clock`, `fs`, `os`, `net`, `threads`, …) and fills the rest with
`Host`'s. To fault one call under `Host`'s real code paths, wrap its `Kernel`
(`Host::with_kernel`): that reaches the calls `RAW_CALLS` lists, every file call and the system
calls among them. For an answer that is no error, such as a file read back torn, replace the part.
Either way, `sites!` names the one call of a library to fault. A simulator implements
`World` itself and answers every call.

## What's in the guide

[The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) teaches the world
area by area: each chapter starts from the problem its area solves, draws the mechanism, and ends
with short compiled examples, the guarantees and limits, and a checklist. It assumes Rust and
nothing else.

**Start here:**

- **Evaluating worldports:** [00](https://github.com/serle/worldports/blob/main/docs/guide/00-overview.md), [01](https://github.com/serle/worldports/blob/main/docs/guide/01-worlds.md) and [02](https://github.com/serle/worldports/blob/main/docs/guide/02-waiting.md), then the guarantees and limits of the chapter for your area.
- **Writing code against `World`:** 00 to 03 in order, then the chapter for each part your code touches, and [11](https://github.com/serle/worldports/blob/main/docs/guide/11-calls.md) to fault one call in a test.
- **Writing a world or a simulator:** 01 to 03, then [13](https://github.com/serle/worldports/blob/main/docs/guide/13-threads.md) to [17](https://github.com/serle/worldports/blob/main/docs/guide/17-conformance.md).

| Chapter | What you learn |
|---|---|
| [00 The world idea](https://github.com/serle/worldports/blob/main/docs/guide/00-overview.md) | why code that touches the operating system is hard to test, and the one idea worldports is built on |
| [01 Worlds and their parts](https://github.com/serle/worldports/blob/main/docs/guide/01-worlds.md) | `World` and its parts; `Host`, `parts!`, the stand-ins, a world of your own, and the `Kernel` seam |
| [02 The waiting rule](https://github.com/serle/worldports/blob/main/docs/guide/02-waiting.md) | a plain call never blocks; every wait has a deadline; one wait over many descriptors |
| [03 Time](https://github.com/serle/worldports/blob/main/docs/guide/03-time.md) | deadlines against calendar time, the cycle counter, and a clock a test moves |
| [04 Files](https://github.com/serle/worldports/blob/main/docs/guide/04-files.md) | durable writes, no-wait reads, `statx`, and whether storage is real |
| [05 Net](https://github.com/serle/worldports/blob/main/docs/guide/05-net.md) | sockets, a datagram's metadata, batches, name lookups with a deadline, device facts |
| [06 The ring](https://github.com/serle/worldports/blob/main/docs/guide/06-ring.md) | `io_uring` from first principles, and a drop that never frees what the kernel may write |
| [07 Processes and signals](https://github.com/serle/worldports/blob/main/docs/guide/07-processes-signals.md) | children as pidfds, pipes, workers, and signals as readable events |
| [08 Heterogeneous hosts](https://github.com/serle/worldports/blob/main/docs/guide/08-heterogeneous.md) | device floors, CPU features, vendor libraries' descriptors and blocking calls |
| [09 Memory and randomness](https://github.com/serle/worldports/blob/main/docs/guide/09-memory-random.md) | mappings, huge pages, NUMA, DMA maps, and seeded random streams |
| [10 The other parts](https://github.com/serle/worldports/blob/main/docs/guide/10-other-parts.md) | the program's own services and stores, shared memory, loaded libraries, the environment |
| [11 Labelled calls and faults](https://github.com/serle/worldports/blob/main/docs/guide/11-calls.md) | naming one call with `sites!` and making exactly that call fail |
| [12 Staying in the world](https://github.com/serle/worldports/blob/main/docs/guide/12-staying-in-the-world.md) | the lint list that catches calls around `w` |
| [13 Threads](https://github.com/serle/worldports/blob/main/docs/guide/13-threads.md) | threads, locks and atomics with deadlines, at no cost on `Host` |
| [14 Cells](https://github.com/serle/worldports/blob/main/docs/guide/14-cells.md) | values made once per world, and why not `OnceLock` |
| [15 Simulation](https://github.com/serle/worldports/blob/main/docs/guide/15-simulation.md) | how a simulator chooses and replays thread orders, and what it cannot see |
| [16 Fork](https://github.com/serle/worldports/blob/main/docs/guide/16-fork.md) | what `fork` breaks in a threaded program, and every guard against it |
| [17 Conformance](https://github.com/serle/worldports/blob/main/docs/guide/17-conformance.md) | writing a part or a whole world, and checking it against the contract's cases |
| [18 How the code is laid out](https://github.com/serle/worldports/blob/main/docs/guide/18-codebase.md) | the crates, their rules, and the lanes that check them |
| [19 AF_XDP](https://github.com/serle/worldports/blob/main/docs/guide/19-af-xdp.md) | frames through memory shared with the kernel: the UMEM, the four rings, a token per frame |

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
- **Stray calls are flagged.** The package ships `world-lint.toml`, a clippy deny-list of every
  call that goes around the world, each entry naming the world call that replaces it.

## Platform

Linux 7.0 or later, on x86-64 or AArch64; any other target is a compile error. `Host::checked()`
checks the running kernel once at startup. Code on a device's own processor (a BlueField DPU's Arm
cores, Linux 6.8) starts with `Host::checked_on`, and the calls above its floor say so. Without its
`std` feature, `worldports` builds `Clock` and `Timestamp` on any target. The minimum supported
Rust version is 1.100.

## A companion device layer

worldports is the bottom layer of a stack for heterogeneous hosts. A device layer that builds on
it, with discovery, lifecycles and typed handles for GPUs, NICs, DPUs and FPGAs, is coming
separately; every call it makes to the kernel or a vendor library goes through the world.

## Roadmap

Async support is coming. 0.3 is the sans-IO, caller-driven base: plain calls that never block,
`_by` forms with deadlines, the epoll poller and the `io_uring` ring, which is what an executor
builds on. An async face over the same worlds comes in a later release.

## Links

- API documentation: [worldports](https://docs.rs/worldports) and
  [worldports-host](https://docs.rs/worldports-host) on docs.rs
- [The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md)
- What changed: [CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md)
- Contributing: run `cargo xtask ci` before a change; `cargo xtask` lists the lanes.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
