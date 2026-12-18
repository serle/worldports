# The world idea: what worldports is for

This chapter says what problem worldports solves, gives the one idea the whole library is built
on, draws the big picture, and maps the rest of the guide. It assumes you write Rust and have
used `std::fs`, `std::time` and threads; it assumes nothing about worldports, simulation testing
or the Linux interfaces the later chapters cover. Every term is defined where it first appears.

-----

## 1. The problem: code that touches the operating system is hard to test

A **system call** is a request a program makes to the operating system's kernel: read a file,
open a socket, map memory, ask the time. `std::fs::read`, `Instant::now` and
`TcpStream::connect` are thin wrappers over system calls. Call each such entry into the outside
world a **door**: the program's own memory is inside, and everything a door leads to (the disk,
the clock, the network, other processes) is outside, where the program does not decide what
happens.

Doors make code hard to test for three reasons.

- **The outside moves on its own.** Time passes whether the test wants it to or not. A watchdog
  that declares a quote feed stale after 60 seconds of silence needs a test that waits 60
  seconds, or a test that never checks the stale path at all.
- **The outside answers what the machine in front of it says.** An `fsync` (the call that makes
  written data durable) almost never fails on a developer's laptop. A peer almost never resets a
  connection halfway through a message. So the code that handles those failures, often the code
  that matters most when something goes wrong in production, is the code no test has run.
- **The outside is not reproducible.** A test that fails once in a thousand runs on a loaded CI
  machine fails because of timing: which thread ran first, how long a read took. Run it again
  and the timing differs, so the failure cannot be replayed and studied.

A **nondeterministic** input is one whose value the program and its test do not fix: the time,
the order threads run in, what a read returns. Every door is a source of nondeterminism, and a
test controls none of them while the program calls `std` and `libc` directly.

The usual fixes each leave a gap. Mocking one trait at a time needs a trait per dependency, and
two libraries in one program end up with two fake clocks that disagree. A global failpoint
injects a fault but cannot answer a read or move time. A simulation runtime replaces the async
runtime, but files, environment variables and raw system calls stay outside it.

-----

## 2. The idea: make the outside world a value

worldports puts every door behind one value. A program holds one `w: W`, where `W: World`, and
calls through it: `w.clock().now()` instead of `Instant::now()`, `w.fs().read(p)` instead of
`std::fs::read(p)`, `w.env().var(k)` instead of `std::env::var(k)`.

A **world** is a value that implements the trait [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html). It hands out
**parts**, one per kind of door: the clock, the files, the environment, the system calls, the
network, threads, randomness, child processes, signals, shared memory and the dynamic loader.
Which world the program is given decides what each door leads to.

```text
   without a world                           with a world

   your code                                 your code, generic over  W: World
     |  Instant::now()                         |  w.clock().now()
     |  std::fs::read(p)                       |  w.fs().read(p)
     |  libc::mmap(..)                         |  w.os().mmap_anon(..)
     v                                         v
   the real machine, always                  +---------+-------------------+------------------+
                                             | Host    | parts! { .. }     | your own world   |
   a test cannot get between                 | the     | Host, with the    | every call       |
   the code and the kernel                   | real    | parts a test      | answered from    |
                                             | machine | names replaced    | a model          |
                                             +---------+-------------------+------------------+
```

An analogy: a flight simulator gives the pilot the same controls as the aircraft, and what is
behind them decides whether the plane is real. The precise statement is the one above: the
program's code is generic over `W: World`, so it compiles once against the contract and runs on
whichever world it is handed. Production hands it [`Host`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html), the real machine; a test hands it a
world whose clock moves only when the test says, whose files live in memory, or whose `fsync`
fails on the second call.

Three things follow from making the world a value.

- **Zero cost in production.** `Host` is zero-sized, and most of its calls are the `std` call or
  system call they replace, inlined. Generic code on `Host` compiles to the code it would have
  been without the parameter.
- **One seam for every library.** A program and the libraries it uses take the same `w`, so one
  test controls time, files and environment across all of them.
- **Room for full simulation.** `World` is an open trait. A **deterministic simulator** is a
  world that answers every call from a model and chooses which thread runs next from a seed, so
  it can replay a failing run exactly. The program under test does not change.

-----

## 3. The big picture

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
  |   (the program's clients for its own services and data stores)           |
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

Read it top to bottom.

| Layer | What it is | Crate |
|---|---|---|
| your program | code generic over `W: World`, calling parts | yours |
| `World` and the parts' traits | the **contract**: what a world must answer, and nothing about how | `worldports` |
| `Host` | the production world: the real clock, files and system calls | `worldports-host` |
| `parts!` | a world built from `Host` with some parts replaced | `worldports-host` |
| [`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html) | the layer under `Host`'s system calls, one method per call, which a test can wrap to fault one call: the system-call part's calls and the files part's storage calls, syncs included; every call, a wait or a whole-file read included, can be refused with an error, and for another answer a test replaces the part ([11](11-calls.md)) | `worldports-host` |
| a simulated world | any crate's own `World` | anyone's |

The contract crate, `worldports`, makes no system call and links no C library. The reference
implementation, `worldports-host`, holds `Host` and the helpers tests use. A program names
`worldports-host` once, as the default type of its root; everything below the root is written
against the contract alone.

The bottom line of the diagram matters. worldports is built for a **heterogeneous-compute host**:
a Linux machine with attached GPUs, network cards with RDMA (remote direct memory access, where
one machine's card reads or writes another's memory without its processor), data-processing
units (DPUs), FPGAs and NVMe drives. Code on such a machine maps and pins memory, drives
`io_uring`, reads device facts and waits on vendor libraries' descriptors. Each of those is a door
too, which is why the world reaches as far as it does. Chapter [08](08-heterogeneous.md) covers that side.

-----

## 4. A first example

**A watchdog for a quote feed.** The feed is SPX (S&P 500 index) quotes, and it is stale once no
quote has arrived for a minute. The code is written once, generic over the world, with `Host` as
the default so production never names it.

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

Notice what changed between production and the test: one argument. `FeedWatch` has no clock
trait of its own and no test-only constructor.
[`parts! { clock: .. }`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.parts.html)
builds `Host` with its clock replaced by a
[`ManualClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.ManualClock.html),
which moves only when `advance` is called, so the test reaches the stale path without waiting a
minute, and checks it exactly at its edge. Clock reads are instant; a wait on a real socket still
takes real time, even beside a manual clock (chapter [02](02-waiting.md), section 3e).
[`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html) is a reading of the
world's deadline clock; chapter [03](03-time.md) explains why it is not a calendar time.

-----

## 5. Map of the guide

| Chapter | What it teaches |
|---|---|
| [00 The world idea](00-overview.md) | this chapter: the problem, the idea, the picture |
| [01 Worlds and their parts](01-worlds.md) | `World`, `Host`, `parts!`, stand-ins, a simulated world, the `Kernel` seam beneath `Host` |
| [02 The waiting rule](02-waiting.md) | plain calls never block and answer "nothing yet"; `_by(deadline)` forms; why per-call no-wait flags |
| [03 Time](03-time.md) | `Clock`, `Timestamp` against `WallTime`, the cycle counter, `ManualClock` |
| [04 Files](04-files.md) | the `Fs` part, `Reach`, no-wait reads, `statx`, durability |
| [05 Net](05-net.md) | sockets, message metadata, batches, the error queue, name lookups with a deadline, device facts |
| [06 The ring](06-ring.md) | `io_uring` from first principles, slot claims and the books, chains, NVMe passthrough |
| [07 Processes and signals](07-processes-signals.md) | spawning over pidfds, pipes, workers, signals as readable events |
| [08 Heterogeneous hosts](08-heterogeneous.md) | the device floor, CPU features on two architectures, vendor libraries' descriptors |
| [09 Memory and randomness](09-memory-random.md) | memory on `Os` (mappings, huge pages, NUMA, pinning, memfd seals, device DMA maps), and `Random` with seeded streams |
| [10 The other parts](10-other-parts.md) | the program's own `Endpoint` and `Store`, `Shm`, `Loader` and `Env` |
| [11 Labelled calls and faults](11-calls.md) | labelling a call with `sites!` and `w.at`, observing it, and faulting exactly one call of a program |
| [12 Staying in the world](12-staying-in-the-world.md) | the world-lint list, and keeping raw calls out of simulated code |
| [13 Threads](13-threads.md) | the `Threads` part, joins and locks with deadlines, the world's atomics, leaked threads |
| [14 Cells](14-cells.md) | values cached per world, and why not `OnceLock` |
| [15 Simulation](15-simulation.md) | interleavings, scheduling points, seeds and replay, the `Scheduler` hook |
| [16 Fork](16-fork.md) | why `fork` is dangerous in a threaded program, and every guard worldports uses |
| [17 Conformance](17-conformance.md) | writing your own world and checking it against the contract's cases |
| [18 How the code is laid out](18-codebase.md) | the crates and their modules, the dependency rules, the invariants and the lanes that check them |

-----

## 6. How to read it

**Read 00 to 03 in order.** They build the vocabulary every other chapter uses: a world and its
parts (01), the waiting rule every part follows (02), and the clock every deadline is read on
(03). After that, the chapters fall into three groups, numbered in reading order. Most
chapters of the first group stand on 00 to 03 alone, but not all: 11 continues 04's durable save,
the concurrency group is read from 13 down, and 17's last sections assume 15 and 16. The arrows
are the real dependencies:

```text
   00 ─► 01 ─► 02 ─► 03 ─┬─► using a world:        04  05  06  07  08  09  10  12
                         │                          │
                         │                          └─► 11 (continues 04's save; uses 01 §3e)
                         │
                         ├─► concurrency:          13 ─► 14 ─► 15
                         │                          │     │
                         │                          └─────┴─► 16
                         │
                         └─► implementing a world: 17 (its fork and simulator parts: after 15, 16)
                                                   18 (any time)
```

Every chapter after this one has the same shape: the problem (what goes wrong without this,
with every term defined where it first appears), the idea (with a diagram for each mechanism),
how worldports does it (the types, linked to docs.rs), a short usage section, the guarantees and
limits, a checklist, and further reading. [The index](README.md) suggests where to start for what
you are doing.

**The code is real.** Every `rust` block in the guide is compiled and run as a test of the
worldports repository, so it matches the release it documents. A block marked `no_run` compiles
but is not run, because it needs a device, privileges or a long wait; the prose says which. Any
number shown (a cost, a rate) comes from a run that the text names.

-----

## 7. Guarantees and limits

What worldports promises, in one place; each later chapter states its own area's share.

- **Plain calls never block.** A call that waits on another party (a peer, a child, another
  thread) answers at once, with `Ok(None)` for "nothing yet"; its `_by(deadline)` form waits until
  a deadline on the world's clock (chapter [02](02-waiting.md)). Disk I/O and syncs are not waits
  in that sense: a plain file read or a sync may block for the device (chapter [04](04-files.md)).
- **Production costs nothing extra.** `Host` and its parts are zero-sized, and the calls that
  mirror `std` are `std`'s, inlined (chapter [01](01-worlds.md)).
- **Handles are fork-safe.** The long-lived handles notice a fork and refuse to act in the child
  (chapter [16](16-fork.md)).
- **The contract is checkable.** `worldports::conformance` holds one case per rule, so any world
  can check itself against the cases `Host` passes (chapter [17](17-conformance.md)).

What it does not do:

- **It is not a simulator.** worldports supplies the seam a simulator plugs into; the simulator
  itself is a separate piece of software.
- **It does not keep code inside the world by force.** A call that goes around `w`
  (`Instant::now()`, `std::fs::read`) still compiles and still works, but no test controls it. The
  shipped lint list flags such calls (chapter [12](12-staying-in-the-world.md)).
- **It runs on Linux 7.0 or later, on x86-64 or AArch64.** Any other target is a compile error.
- **It is synchronous today,** apart from `Clock::sleep_by_async` and the program's own `Endpoint`
  and `Store`, whose calls return the program's client's futures, which worldports does not poll
  ([10](10-other-parts.md), section 3d). 0.3 is the caller-driven base (plain calls, deadlines, the
  poller and the ring); an async face over the same worlds is coming in a later release.
- **It is experimental.** The API changes in any 0.x release.

-----

## 8. Checklist

- Does your code call `std::time`, `std::fs`, `std::env`, `std::thread` or `libc` directly? Each
  such call is a door a test cannot hold.
- Store one `W: World` at your program's root, with `Host` as the default type parameter.
- Below the root, take `w: &impl World` per call, and `w.clone()` for a thread that outlives a call.
- Name `worldports-host` only at the root; write libraries against `worldports` alone.
- In a test, start from `parts! { .. }` and replace only the parts the test must control.
- Call `Host::checked()` once in `main`, so an old kernel is refused with a typed error.

-----

## 9. Further reading

- The contract on docs.rs: [worldports](https://docs.rs/worldports/0.3.0/worldports/), starting at
  [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html).
- The reference implementation: [worldports-host](https://docs.rs/worldports-host/0.3.0/worldports_host/),
  starting at [`Host`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html)
  and [`parts!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.parts.html).
- In this guide: [01 Worlds and their parts](01-worlds.md) next; [the index](README.md) for where
  to start; [18 How the code is laid out](18-codebase.md) for the codemap and its invariants.
- [`syscalls(2)`](https://man7.org/linux/man-pages/man2/syscalls.2.html): what a system call is,
  and the list of Linux's.
