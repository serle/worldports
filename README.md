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

worldports makes this easier, on exactly the machine where it is hardest: a **heterogeneous-compute
host**, a Linux machine with GPUs, RDMA NICs, DPUs, FPGAs and NVMe drives attached. Code there maps
and pins memory, reads device facts, drives `io_uring` and NVMe passthrough, waits on vendor
libraries' descriptors, and may run on a DPU's own Arm cores. Every one of those doors goes
through the world, so a test, or a deterministic simulator, can stand in for all of them at once,
fault any single call, and replay a failing run exactly.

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
         | system call: the    |   +-------------------+   +-------------------+
         | seam a test faults  |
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

`parts!` takes any part by key (`clock`, `fs`, `os`, `net`, `threads`, …) and fills the rest with
`Host`'s. To fault one system call under `Host`'s real code paths, wrap its `Kernel`
(`Host::with_kernel`); to fault one labelled call of a library, name it with `sites!`. A
simulator implements `World` itself and answers every call.

## What's in the guide

[The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) teaches the world
area by area: each chapter starts from the problem its area solves, draws the mechanism, and ends
with short compiled examples, the guarantees and limits, and a checklist. It assumes Rust and
nothing else.

| Group | Chapters | What you learn |
|---|---|---|
| The foundations | [00 the world idea](https://github.com/serle/worldports/blob/main/docs/guide/00-overview.md), [01 worlds and parts](https://github.com/serle/worldports/blob/main/docs/guide/01-worlds.md), [02 the waiting rule](https://github.com/serle/worldports/blob/main/docs/guide/02-waiting.md), [03 time](https://github.com/serle/worldports/blob/main/docs/guide/03-time.md) | what a world is and the four ways to get one; why a plain call never blocks and every wait has a deadline; waiting on many descriptors with `poll` and the epoll poller; deadlines against calendar time, and a clock a test moves |
| Using a world | [04 files](https://github.com/serle/worldports/blob/main/docs/guide/04-files.md), [05 net](https://github.com/serle/worldports/blob/main/docs/guide/05-net.md), [06 the ring](https://github.com/serle/worldports/blob/main/docs/guide/06-ring.md), [07 processes and signals](https://github.com/serle/worldports/blob/main/docs/guide/07-processes-signals.md), [08 heterogeneous hosts](https://github.com/serle/worldports/blob/main/docs/guide/08-heterogeneous.md), [09 memory and randomness](https://github.com/serle/worldports/blob/main/docs/guide/09-memory-random.md), [10 the other parts](https://github.com/serle/worldports/blob/main/docs/guide/10-other-parts.md), [11 labelled calls](https://github.com/serle/worldports/blob/main/docs/guide/11-calls.md), [12 staying in the world](https://github.com/serle/worldports/blob/main/docs/guide/12-staying-in-the-world.md) | durable writes and `statx`; sockets, message metadata and device facts; `io_uring` from first principles; children as pidfds and signals as events; device floors and vendor libraries; memory, NUMA and DMA maps, seeded randomness; the program's own services and stores, shared memory, loaded libraries and the environment; faulting exactly one call; the lint list that catches calls around `w` |
| Concurrency | [13 threads](https://github.com/serle/worldports/blob/main/docs/guide/13-threads.md), [14 cells](https://github.com/serle/worldports/blob/main/docs/guide/14-cells.md), [15 simulation](https://github.com/serle/worldports/blob/main/docs/guide/15-simulation.md), [16 fork](https://github.com/serle/worldports/blob/main/docs/guide/16-fork.md) | threads, locks and atomics with deadlines at no cost on `Host`; values made once per world; how a simulator chooses and replays thread orders; what `fork` breaks and every guard against it |
| Implementing a world | [17 conformance](https://github.com/serle/worldports/blob/main/docs/guide/17-conformance.md), [18 how the code is laid out](https://github.com/serle/worldports/blob/main/docs/guide/18-codebase.md) | writing a part or a whole world and checking it against the contract's cases; the crates, their rules, and the lanes that check them |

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
