# worldports

Make the outside world a value. A program stores one `W: World` at its root and calls its parts
(`w.clock()`, `w.fs()`, `w.net()`, `w.os()`, …) instead of `std` and the system calls. In
production `W` is `Host`, the real Linux machine at zero cost; in a test it is any other world,
and the program does not change.

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0.

New to worldports? [The guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) teaches the world area by area, from the problem each part
solves to a short, compiled example of it.

## Why

Code that touches the operating system is hard to test deterministically. Time moves on its own,
the file system and the network answer whatever the machine in front of them says, and the paths
that matter most when things go wrong (an `fsync` that fails, a peer that resets, a signal that
lands mid-save, a device that is missing) cannot be reached from a unit test at all. So the code
that handles failure is the code least tested.

worldports makes this easier, on exactly the machine where it is hardest. That machine is not just
any Linux box: it is a **heterogeneous-compute host** with a mix of attached hardware: GPUs, RDMA
NICs, DPUs, FPGAs and NVMe drives. Code on such a host maps and pins memory, reads interface and
device facts, drives `io_uring` and NVMe passthrough, waits on vendor libraries' descriptors, and
may run on a DPU's own Arm cores. Each of those is a door to the outside, and each needs a seam a
test can hold. That is why worldports has so much surface: every door the program uses goes through
the world, so a test, or a deterministic simulator, can stand in for all of them at once, fault any
single call, and replay a failing run exactly.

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
simulator implements `World` itself and answers every call. The
[worldports README](https://github.com/serle/worldports/blob/main/crates/worldports/README.md)
walks through each.

## The parts at a glance

- **`Clock`**: a step-free `now` for deadlines, `sleep_by`, and the cycle counter (`ticks`,
  `tick_rate`: the TSC on x86-64, `CNTVCT_EL0` on AArch64). Calendar time is a separate type,
  `WallTime`.
- **`Os`**: mappings, huge pages, NUMA policy, memfds and seals, `mlock`, IOMMU and DMA mappings,
  descriptors, futex waits, `poll` and the epoll `Poller`, eventfds, process identity, limits and
  scheduling; `cpu_features`, a set of `CpuFeature`s for x86-64 and AArch64 alike.
- **`Ring`**, under `Os`: `io_uring` with registered slots and fixed files (send, receive, accept,
  read, write, sync, timeouts, cancels), and **NVMe passthrough** on the same ring (`nvme_read`,
  `nvme_write`, `nvme_flush`, `nvme_identify`).
- **`Fs`**: whole files, handles, positional I/O with per-call flags (`DSYNC`, `NOWAIT`, atomic
  writes), `statx` with its direct-I/O and atomic-write facts, renames without overwrite,
  writeback ranges, file times and encryption facts.
- **`Net`**: TCP, UDP and Unix sockets, descriptor passing, messages with ECN, GSO/GRO and
  timestamps, batches, and name lookups with a deadline; and the **interface and device facts**:
  links (`rtnl_getlink`), ethtool's driver, channels, rings and timestamping, **RDMA**
  (`rdma_sys_get`, `rdma_dev_get`), **DCB** (PFC, ETS, app priorities), and a NIC's **PHC**, read
  only (`phc_gettime`, `phc_offset`).
- **`Threads`**: spawn, `join_by`, park, the atomics, and a mutex, condition variable and barrier
  whose every wait has a deadline, so a simulator can schedule them.
- **`Random`**: the kernel's randomness, and reproducible streams drawn from a seed.
- **`Processes`**: a `Command` as plain data, `spawn` over `pidfd_spawn`, pipes, `wait_by`, and
  workers forked from a fork server, safe from a program with many threads.
- **`Signals`**: a signal as a descriptor one wait can hold (`subscribe`, `recv_by`), and sending
  one to a child, a group or a thread.
- **`Env`, `Shm`, `Loader`**: environment variables, named shared memory, and `dlopen` with the
  symbol lookups a vendor library is loaded through.
- **`LibraryFd`**: a vendor library's own descriptor (a device's completion channel, an
  `AF_XDP` socket), borrowed so the poller, `poll` and the ring can wait on it beside the
  program's sockets.
- **Vendor libraries' blocking calls**: a library entry that blocks with no timeout of its own is
  never called on a caller's wait path. Make its descriptor non-blocking and wait on it with a
  deadline, or call the entry on a thread from `w.threads().spawn` and wait for that thread with
  `join_by(deadline)`.
- **The device floor**: `Host::checked_on(DeviceFloor::BLUEFIELD)` runs on a DPU's Arm cores,
  whose vendor kernel is older than 7.0; each call that needs a newer kernel answers `Unsupported`
  with `BelowFloor`, or takes its stated fallback.

## Guarantees

- **Plain calls never block.** A call that could wait answers at once, with `Ok(None)` for
  "nothing yet". `Host` passes the kernel a per-call no-wait flag, or keeps the descriptor
  non-blocking, so even a blocking socket a library handed over never stalls the caller.
- **`_by` forms keep their deadlines.** `recv_by`, `wait_by`, `lock_by`, `poller_wait_by` and the
  rest wait until a `Timestamp` on the world's own clock, and a deadline reached is `None`, never
  an error. Under a `ManualClock` or a simulator, the deadline is the test's.
- **Handles are fork-safe.** The poller, the ring, signal subscriptions, children and thread
  handles notice a fork: in a forked child each call answers `Forked`, and dropping one leaves the
  parent's resource alone. `ChildSafe<T>` gives a program's own values the same guard.
- **The conformance suite.** `worldports::conformance` holds one function per rule, for every
  part, using the contract alone, so any world (a double, a simulator) checks itself against the
  same cases `Host` passes.
- **The world-lint list.** The `worldports` package ships `world-lint.toml`: clippy's
  `disallowed-methods`, `disallowed-types` and `disallowed-macros` for every call that goes
  around the world (`Instant::now`, `std::fs::read`, `libc::getpid`, …), each naming the door
  that replaces it.

## Platform

Linux 7.0 or later, on x86-64 or AArch64; any other target is a compile error. Every mainline
kernel feature up to 7.0 is assumed, and `Host::checked()` checks the running kernel once at
startup. The one exception is the device floor: code on a device's own processor (a BlueField
DPU's Arm cores, Linux 6.8) starts with `Host::checked_on`, and the calls above its floor say so.
Without its `std` feature, `worldports` builds `Clock` and `Timestamp` on any target. The minimum
supported Rust version is 1.100.

## A companion device layer

worldports is the bottom layer of a stack for heterogeneous hosts. A device layer that builds on
it, with discovery, lifecycles and typed handles for GPUs, NICs, DPUs and FPGAs, is coming
separately. Every call it makes to the kernel or a vendor library goes through the world, which is
why the world reaches as far as it does.

## Roadmap

Async support is coming. 0.3 is the sans-IO, caller-driven base: plain calls that never block,
`_by` forms with deadlines, the epoll poller and the `io_uring` ring, which is what an executor
builds on. An async face over the same worlds comes in a later release. Later releases also widen
typed device access.

## Links

- API documentation: [worldports](https://docs.rs/worldports) and
  [worldports-host](https://docs.rs/worldports-host) on docs.rs
- The guide, one chapter per area of the world: [docs/guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md); the
  codemap and its invariants are its last chapter,
  [How the code is laid out](https://github.com/serle/worldports/blob/main/docs/guide/15-codebase.md)
- What changed: [CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md)
- Contributing: run `cargo xtask ci` before a change; `cargo xtask` lists the lanes.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
