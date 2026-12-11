# Codemap

worldports is three shipping crates, the contract, its reference implementation and the
contract's proc macro, and the test-only packages that check them.

## Crates

| Crate | Role | What it is |
|---|---|---|
| `crates/worldports` | surface | the contract: `World`, its parts' traits, their value types, `Timestamp`, the kernel floor's values |
| `crates/worldports-host` | surface | the reference implementation: `Host`, `Parts`, `parts!`, the clocks, the parts over `std` and the system calls, child processes and workers, and the fork guard |
| `crates/worldports-macros` | macros | the proc macro behind `worldports::sites!`, reached only through it |
| `tests/world/world-tests` | tests | the one test binary of the tier, `world`, the doc tests of the contract's README and the repository's, and the `SimThreads` stand-in its compile-fail cases import |
| `tests/world/fixtures/nostd` | fixture | `Clock` and `Timestamp` build in a `#![no_std]` crate |
| `tests/world/fixtures/onedep` | fixture | the README's program, with one line for each crate and one labelled call; the release scan's subject, with a feature per plant |
| `tests/world/fixtures/outside` | fixture | a whole world, every part, built from the contract alone, its completion ring simulated in memory |
| `xtask` | bin | the lanes, and the world-lint list's generator (it reads `RAW_CALLS` from worldports-host) |

Every package under `tests/` is `publish = false`, version `0.0.0`, and is reached only as a
dev-dependency or by a lane.

## Inside `crates/worldports`

| Module | Holds |
|---|---|
| `prelude` | the traits a caller needs in scope, re-exported |
| `clock` | `Clock`; `Timestamp` (the deadline clock, never a date), `WallTime` and `WallClockId` (the calendar), `Ticks` and `TickRate` (the cycle counter) |
| `world` | `World` and its aliases; `descriptor` (`Descriptors`, `AsDescriptor`), `fs`, `env`, `os`, `shm`, `loader`, `random`, `threads` (`Threads`, `Scheduled`, the atomic traits, `NoThreads`, the scheduler hook `Scheduler`), `stand_in` (`NoFs`, `NoEnv`, `NoOs`, `NoShm`, `NoLoader`, `Never`), `net`, `processes` (`Processes`, `Command`, `Stdio`, `ChildFd`, `ChildPipes`, `WorkerMain`, `WorkerRequest`, `WorkerStart`, `NoProcesses`), `signals` (`Signals`, `SignalSet`, `SigAction`, `Disposition`, `AltStack`, `NoSignals`), `fork`, `site` (the labelled views and call markers), `tables` (`sites!`, `Sites::linked()`), `flags`; `hand_back` (`HandBackError`, `Discard`), `fs_io` (`FileReader`, `FileWriter`) |
| `__private` | what the macros' expansions name: the proc macro, `linkme` and the link section (hidden) |
| `kernel` | `KernelVersion`, `KernelTooOld`, the release parser |
| `conformance` | checks of any world's answers against the contract's rules, one function per case and one module per part, using only the contract: `Breach` (the case, the call and the answer), `Forker` and `ChildEnd` for the cases that fork, `seam` (`Simulator`, `RunEnd`, `Schedule`) for the simulator-only cases, `case` (the timing checks on the world's clock: at once, at the deadline, a blocking descriptor rescued by a world thread), and the checks with their own errors, `loader_coherence` and `fds_truncation` |

## Inside `crates/worldports-host`

| Module | Holds |
|---|---|
| `host`, `parts`, `foreign` | `Host`; `Parts` and `parts!`; `foreign_part!` |
| `clock` | `ProcessClock`, `SystemClock` (step-free, from the process's anchor), `ManualClock`, `TokioClock`; `counter`, the cycle counter's reads and its rate, discovered once per process outside any `Kernel` |
| `fs`, `env`, `os`, `shm`, `loader`, `random`, `net` | `StdFs` (its storage calls through its `Kernel`), `StdEnv`, `LibcOs` (each typed call between its kernel's `enter` and `leave`), `PosixShm`, `DlLoader`, `LibcRandom`, `Live` |
| `threads` | `LibcThreads` (a cast of `LibcOs`), `LibcJoinHandle` and `LibcThread`; `word`, the mutex, condition variable and barrier algorithms written once over a futex, which the loom models (`--cfg worldports_loom`) run over an emulated one; `lock`, `LibcMutex`, `LibcCondvar`, `LibcBarrier`; the `Scheduled` impls of every host part |
| `os::ring` | `LibcRing` over `io_uring`; `ledger`, the books of its slots, fixed-file entries and operations, with no `unsafe`; `queue`, the program's end of each ring the kernel shares, written over words; `layout`, the checks of the shape asked and the layout the kernel answered; `prep`, an operation checked and encoded as an entry, with what the kernel reads after the push (a message's header, built by `linux::net`'s `MsgRoom`) in the operation's scratch; `push`, the pushes, the submit and the bounded wait; `next`, `LibcCompletion` and `ring_next`; `reap`, the completions and the drop's drain; `os_impl`, the ring's block of `LibcOs`'s `Os` implementation. The loom models run the queues and the books against a modelled kernel |
| `descriptor` | `HostDescriptor` and its `AsDescriptor` impls for every host resource and std descriptor type |
| `fork` | `HostForkGuard` over childsafe |
| `signals` | `LibcSignals` (a cast of `LibcOs`), `LibcSubscription`; `table`, the slot table's algorithm written once over words, which the loom models run over emulated ones; `handler`, the process's 64 slots, their guard on a wipe-on-fork page, and the handler, which makes only atomic operations and one `write(2)` per slot |
| `processes` | `LibcProcesses` (a cast of `LibcOs`), `LibcChild`, `LibcPipeReader`, `LibcPipeWriter`, `SpawnPlan`; `reap`, a child's reap word written once over a futex, which the loom models run over an emulated one; `worker`, `enable_workers!` and the worker's trampoline over forkserver |
| `kernel` | `Kernel` (an `unsafe trait`: one method per system call the typed parts make, defaulting to the real one, `admits_real`, and the hooks), `RawCall`, `RefusedCall`, `RAW_CALLS`, `Linux` and its own file calls, `TypedCall`, `Leaked`, `SiteObserver`; the running kernel, read once; the debug backstop |
| `kept` | `Kept`, a set read and added to without a lock (the loader's tokens and names) |
| `linux` | the raw calls, one function per system call; private |

`lib.rs` re-exports only, in both crates.

## Invariants

- A ring's slots stay mapped while any operation that may write them is in flight: its drop
  unmaps only once its books say nothing is, and otherwise keeps the ring (`Leaked::Ring`).
- A ring push writes no entry until every claim the operation carries is checked against the
  books, and a refused push hands the operation, its slot inside, back whole; a slot is the
  kernel's only from its push to its operation's final completion.
- No plain call of `Host` waits: every call on a descriptor passes the kernel a per-call no-wait
  flag (`MSG_DONTWAIT`, `RWF_NOWAIT`) or runs on a descriptor the world keeps non-blocking (a
  listener, an eventfd, a reopened standard input), which `fcntl_setfl` refuses to make blocking:
  by the world's mark on its own handle, and by asking the kernel what any other handle names
  (`SO_ACCEPTCONN`, the eventfd's `fdinfo`); the eventfd writes refuse a descriptor that is no
  eventfd.
- A conformance case reaches the world only through the contract (no implementation, no `unsafe`), so a simulator outside the workspace runs it on its own world; a fork is the caller's `Forker`.
- The contract never names an implementation: no item, doc or doc link in `crates/worldports`
  names worldports-host or a type of it (the `boundary` lane).
- The contract's normal dependencies are thiserror and, optionally, serde, worldports-macros
  (`macros`) and linkme (`site_tables`): no libc, no system call but the cells' constructor's
  (below), and `#![deny(unsafe_code)]`.
  Its `unsafe fn` declarations are contracts, with `#[expect]`; its `unsafe` blocks are the
  labelled views of those calls, each forwarding its caller's obligation unchanged, and the
  cells' (`world/cells`), each item marked `#[expect]`: their values' pointers, and the
  constructor in `.init_array` that maps the fork generation's wipe-on-fork page and registers
  the `pthread_atfork` child handler, declared by `extern "C"` since the contract has no libc.
- worldports-macros is a leaf: `syn`, `quote` and `proc-macro2`. Its call list equals the
  contract's call markers (a contract unit test).
- A release build of a `Host` program links no site table and no site name, no fork-detection
  code unless it takes a fork guard, no constructor of the fork crates unless it starts workers,
  and always the cells' constructor and the fork handler it registers (the `release-scan` lane,
  each check with a planted build it must catch).
- The contract's flag values are Linux's numbers as literals, and world-tests pins each against
  libc; the exceptions, `Interest`, `Readiness` and `StatusFlags`, are the contract's own bits,
  which a host maps.
- Every trait a world implements is open; the one sealed trait, `Discard`, marks the contract's
  own resource types.
- worldports-host depends on the contract; the contract never depends on it, even as a
  dev-dependency (its README is doc-tested in world-tests).
- forktools never depends on worldports, and the contract names no childsafe or forkserver type.
- `crates/worldports/world-lint.toml` is generated, never edited: `RAW_CALLS` and the generator's
  table of ambient inputs make it, every denial names its door, every path it names that this
  machine can resolve (std's, the `libc` crate's, worldports-host's) resolves to an item of its
  kind, and clippy flags each line of a probe of denied inputs (`lint-list --check`).
- The `names` lane scans what a push publishes: the shipped files (lossily, so a file that is not
  UTF-8 is read), the history of `main`, of the branch `HEAD` is on and of every tag, those
  branches' names, every tag's name, message and tagger, and each branch named to it
  (`names <branch>`) for a push by name; a branch kept local is not scanned. A word is found in
  any case and inside a camel-case join.
- A `Timestamp` and a `WallTime` never convert into each other: no wait takes a `WallTime`, and
  `Timestamp` has no calendar form.
- `Host`, `StdFs`, `LibcOs`, `LibcNet`, `LibcProcesses`, `LibcSignals`, `PosixShm`, `LibcRandom` and `LibcThreads` over `Linux` are zero-sized (`const` assertions beside each
  type); a `Parts` world holds only its parts and its `Cells`.
- `LibcOs` and `PosixShm` reach the kernel only through their `Kernel`, except the waits and a
  ring's enters (each asks `Kernel::admits_real` first), `futex_wake`, the facts read once (`page_size`,
  `cpu_features`), the fork guard and the workers, and `fcntl_getfd_number`/`kcmp_file_number`
  (on `Linux` only). `LibcProcesses` reaches it for every call but its waits (each asks
  `admits_real` first), its search of `PATH` (`std::fs`, admitted as `StdFile`) and the fork
  server's request.
- `StdFs` reaches its `Kernel` for the storage calls (positional I/O, `statx`, `fallocate`,
  `renameat2`, the `ioctl` reads, `futimens`, `sync_file_range`); its whole-file and path calls
  are `std::fs`'s, and its descriptor calls (`fsync`, locks, extended attributes, handles) the
  raw calls directly.
- Every part of a world is `Scheduled` by its `Threads`, a bound on each of `World`'s associated
  types; every host part is scheduled by `LibcThreads<_, _>` and `NoThreads`, and by no other.
- `LibcThreads`' lock and atomic types do not depend on its clock or kernel: `MutexOf<Host, T>`
  is `LibcMutex<T>` and `AtomicOf<Host, V>` std's atomic for every `Host<C, K>` and `Parts`.
- No part call carries a check in a release build: the kernel floor is read by `Host::checked`,
  `World::check_kernel`, and in debug builds by `Host`'s parts; a seeded random generator by
  `Host::checked` only.
- With `std`, both crates build on Linux (`x86_64`, `aarch64`) only: anything else is a
  `compile_error!`.
- The signal handler reaches no `Kernel` and takes no lock: loads, compare-and-swaps and one
  `write(2)` of an eventfd the table never closes in the process that made it; in a forked
  child it touches nothing until the table is reset. Every `CLONE_VM` child starts with every
  signal blocked.
- `LibcSignals` reaches the kernel through its `Kernel` for every call but `recv_by`'s wait
  (which asks `admits_real` first) and the table's guard page, mapped once per process.
- A `tests/` package is never a normal or build dependency of a crate in `crates/`.
