# The worldports guide

worldports makes the outside world a value: a program holds one `w: W`, where `W: World`, and
reaches the clock, the files, the network, its threads and every other door to the operating
system through it, so a test or a simulator can stand in for any of them. This guide teaches the
world area by area. Each chapter starts from the problem its area solves, builds the idea up with
diagrams, shows how worldports does it, and ends with a short usage section of compiled examples,
the guarantees and limits, and a checklist. It assumes you write Rust; it assumes nothing about
worldports, simulation testing or the Linux interfaces it covers, and defines each term where it
first appears.

The guide documents worldports 0.3.0. Every `rust` block in it is compiled and run as a doctest of
the repository, so the examples match the release, and every number in it names the run it came
from.

## Reading order

Read chapters 00 to 03 in order: they build the vocabulary the rest use. After that, each chapter
stands on those four, and can be read in any order.

```text
   00 ─► 01 ─► 02 ─► 03 ─┬─► using a world:        07  08  09  10  12
                         ├─► concurrency:          04  05  06  11
                         └─► implementing a world: 13  14  15
```

## The chapters

| Chapter | In one line |
|---|---|
| [00 The world idea](00-overview.md) | why code that touches the operating system is hard to test, and the one idea worldports is built on |
| [01 Worlds and their parts](01-worlds.md) | `World` and its eleven parts; `Host`, `parts!`, the stand-ins, a world of your own, and the `Kernel` seam beneath `Host` |
| [02 The waiting rule](02-waiting.md) | a plain call never blocks and answers "nothing yet" as `Ok(None)`; every wait is a `_by(deadline)` form |
| [03 Time](03-time.md) | `Timestamp` for deadlines, `WallTime` for the calendar, the cycle counter, and `ManualClock`, the clock a test moves |
| [04 Threads](04-threads.md) | starting and joining threads with deadlines, parking, the world's locks and atomics at no cost on `Host`, and leaked threads |
| [05 Simulation](05-simulation.md) | interleavings, scheduling points, seeds and replay, the `Scheduler` hook, and what a simulator cannot see |
| [06 Cells](06-cells.md) | values made once per world with `cached`, and why not `OnceLock`: fork, simulation and a panicking `init` |
| [07 Files](07-files.md) | the `Fs` part, per-call no-wait reads, `statx`, durability points, and `Reach`, a world's claim about real devices |
| [08 Net](08-net.md) | sockets that never block, a datagram's metadata, batches, the error queue, name lookups with a deadline, device facts |
| [09 The ring](09-ring.md) | `io_uring` from first principles: slot claims and the books, chains, the fixed-file table, a drop that never frees what the kernel may write |
| [10 Processes and signals](10-processes-signals.md) | children as pidfds, pipes, workers from a fork server, and signals as readable events |
| [11 Fork](11-fork.md) | why `fork` is dangerous in a threaded program, every guard worldports uses, and what a program must still do |
| [12 Heterogeneous hosts](12-heterogeneous.md) | the device floor, CPU features on two architectures, vendor libraries' descriptors and blocking calls |
| [13 Staying in the world](13-staying-in-the-world.md) | the world-lint list that flags calls around `w`, and why a deny-list must list every name |
| [14 Conformance](14-conformance.md) | writing a part or a whole world, and checking it against the contract's cases |
| [15 How the code is laid out](15-codebase.md) | the crates and their modules, which may depend on which, the invariants, and the lanes that check them |

## Start here

**Evaluating worldports**, deciding whether it fits a project:
[00](00-overview.md) for the idea and a first example, [01](01-worlds.md) for what a world is made
of, [02](02-waiting.md) for the rule every call follows, then the guarantees and limits section
of the chapter for the area you care about most. [12](12-heterogeneous.md) says what has not yet
run on real hardware.

**Writing code against `World`**, in an application or a library:
[00](00-overview.md) to [03](03-time.md) in order, then the chapter for each part your code
touches ([07](07-files.md) files, [08](08-net.md) sockets, [09](09-ring.md) the ring,
[10](10-processes-signals.md) children and signals, [04](04-threads.md) threads), then
[13](13-staying-in-the-world.md) to keep stray calls out, and [11](11-fork.md) if the program
forks.

**Writing a world or a simulator**, or changing worldports itself:
[01](01-worlds.md) (especially the `Kernel` seam), [02](02-waiting.md) and [03](03-time.md), then
[04](04-threads.md), [05](05-simulation.md) and [06](06-cells.md) for what a simulator schedules,
[11](11-fork.md) for the fork guards, [14](14-conformance.md) to check your world against the
contract, and [15](15-codebase.md) for where everything lives and the rules between the crates.

## Elsewhere

- The API documentation: [worldports](https://docs.rs/worldports/0.3.0/worldports/) and
  [worldports-host](https://docs.rs/worldports-host/0.3.0/worldports_host/) on docs.rs.
- The repository's [README](../../README.md) and [CHANGELOG](../../CHANGELOG.md).
