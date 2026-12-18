# The worldports guide

worldports makes the outside world a value: a program holds one `w: W`, where `W: World`, and
reaches the clock, the files, the network, its threads and every other door to the operating
system through it, so a test or a simulator can stand in for any of them. This guide teaches the
world area by area. Each chapter starts from the problem its area solves, builds the idea up with
diagrams, shows how worldports does it, and ends with a short usage section of compiled examples,
the guarantees and limits, and a checklist. It assumes you write Rust; it assumes nothing about
worldports, simulation testing or the Linux interfaces it covers, and defines each term where it
first appears.

The guide documents worldports 0.4, in development; its links to docs.rs lead to 0.3, the
release there, until 0.4 is out. Every `rust` block in it is compiled and run as a doctest of
the repository, so the examples match the release, and every number in it names the run it came
from. A line in a `rust` block that starts with `#` (such as `# Ok::<(), io::Error>(())`) is
doctest scaffolding: rustdoc hides it, but GitHub shows it.

The examples need `worldports` and `worldports-host` as dependencies. The few that use
[`libc`](https://crates.io/crates/libc) directly also need it: chapters 16 and 17 call `fork` or
`waitpid` and say so where they do, and chapters 09, 10 and 11 compare an error with a `libc`
errno constant such as `libc::EIO`.

## Reading order

Read chapters 00 to 03 in order: they build the vocabulary the rest use. After that the chapters
fall into three groups, numbered in reading order. The arrows below are the real dependencies:

- **Using a world:** any order, except that 11 continues chapter 04's durable save and leans on
  01 §3e's `Kernel` seam, so read 04 first.
- **Concurrency:** read 13 before the rest of its group. 14 (cells) comes before 15
  (simulation), which uses the cells' vocabulary and schedules 13's threads; 16 (fork) builds on
  13 and 14.
- **Implementing a world:** 17's fork and simulator sections assume 16 and 15; the rest of 17,
  and 18, can be read at any time.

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

## The chapters

| Chapter | In one line |
|---|---|
| [00 The world idea](00-overview.md) | why code that touches the operating system is hard to test, and the one idea worldports is built on |
| [01 Worlds and their parts](01-worlds.md) | `World` and its eleven parts; `Host`, `parts!`, the stand-ins, a world of your own, and the `Kernel` seam beneath `Host` |
| [02 The waiting rule](02-waiting.md) | a plain call never blocks and answers "nothing yet" as `Ok(None)`; every wait is a `_by(deadline)` form; one wait over many descriptors with `poll` and the epoll poller |
| [03 Time](03-time.md) | `Timestamp` for deadlines, `WallTime` for the calendar, the cycle counter, and `ManualClock`, the clock a test moves |
| [04 Files](04-files.md) | the `Fs` part, per-call no-wait reads, `statx`, durability points, and `Reach`, a world's claim about real devices |
| [05 Net](05-net.md) | sockets that never block, a datagram's metadata, batches, the error queue, name lookups with a deadline, device facts |
| [06 The ring](06-ring.md) | `io_uring` from first principles: slot claims and the books, chains, the fixed-file table, a drop that never frees what the kernel may write |
| [07 Processes and signals](07-processes-signals.md) | children as pidfds, pipes, workers from a fork server, and signals as readable events |
| [08 Heterogeneous hosts](08-heterogeneous.md) | the device floor, CPU features on two architectures, vendor libraries' descriptors and blocking calls |
| [09 Memory and randomness](09-memory-random.md) | memory on `Os`: mappings, huge pages, NUMA, pinning, memfd seals, device DMA maps; and `Random`, with seeded streams |
| [10 The other parts](10-other-parts.md) | the program's own services and data stores (`Endpoint`/`Port`, `Store`/`Table`), `Shm`, `Loader` and `Env` |
| [11 Labelled calls and faults](11-calls.md) | labelling a call with `sites!` and `w.at`, a `SiteObserver`, the `Kernel` seam, and faulting exactly one call of a program |
| [12 Staying in the world](12-staying-in-the-world.md) | the world-lint list that flags calls around `w`, and why a deny-list must list every name |
| [13 Threads](13-threads.md) | starting and joining threads with deadlines, parking, the world's locks and atomics at no cost on `Host`, and leaked threads |
| [14 Cells](14-cells.md) | values made once per world with `cached`, and why not `OnceLock`: fork, simulation and a panicking `init` |
| [15 Simulation](15-simulation.md) | interleavings, scheduling points, seeds and replay, the `Scheduler` hook, and what a simulator cannot see |
| [16 Fork](16-fork.md) | why `fork` is dangerous in a threaded program, every guard worldports uses, and what a program must still do |
| [17 Conformance](17-conformance.md) | writing a part or a whole world, and checking it against the contract's cases |
| [18 How the code is laid out](18-codebase.md) | the crates and their modules, which may depend on which, the invariants, and the lanes that check them |
| [19 AF_XDP](19-af-xdp.md) | frames between a card's queue and the program through shared memory: the UMEM, its chunks, the four rings, and a token per frame |

## Start here

**Evaluating worldports**, deciding whether it fits a project:
[00](00-overview.md) for the idea and a first example, [01](01-worlds.md) for what a world is made
of, [02](02-waiting.md) for the rule every wait follows, then the guarantees and limits section
of the chapter for the area you care about most. [08](08-heterogeneous.md) says what has not yet
run on real hardware.

**Writing code against `World`**, in an application or a library:
[00](00-overview.md) to [03](03-time.md) in order, then the chapter for each part your code
touches ([04](04-files.md) files, [05](05-net.md) sockets, [06](06-ring.md) the ring,
[07](07-processes-signals.md) children and signals, [13](13-threads.md) threads,
[09](09-memory-random.md) memory and randomness, [10](10-other-parts.md) the other parts),
[11](11-calls.md) to fault one call in a test, then [12](12-staying-in-the-world.md) to keep stray calls out, and
[16](16-fork.md) if the program forks.

**Writing a world or a simulator**, or changing worldports itself:
[01](01-worlds.md) (especially the `Kernel` seam), [02](02-waiting.md) and [03](03-time.md), then
[13](13-threads.md), [14](14-cells.md) and [15](15-simulation.md) for what a simulator schedules,
[16](16-fork.md) for the fork guards, [17](17-conformance.md) to check your world against the
contract, and [18](18-codebase.md) for where everything lives and the rules between the crates.

## Elsewhere

- The API documentation: [worldports](https://docs.rs/worldports/0.3.0/worldports/) and
  [worldports-host](https://docs.rs/worldports-host/0.3.0/worldports_host/) on docs.rs.
- The repository's [README](../../README.md) and [CHANGELOG](../../CHANGELOG.md).
