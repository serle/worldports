# How the code is laid out: the crates, their modules, and the rules between them

This chapter is for someone about to change worldports itself, or to read its source while writing
a world: where each piece lives, which crate may depend on which, the invariants the code keeps,
and the lanes (`cargo xtask <lane>`) that check them before a change lands. It assumes the
vocabulary of chapters [00](00-overview.md) to [03](03-time.md) and refers to the other chapters
for what each module does.

-----

## 1. The problem

Some terms first.

| Term | Meaning |
|---|---|
| **workspace** | one Cargo repository holding several packages, built and tested together |
| **shipping crate** | a package published to crates.io; every other package is for tests or tooling and is never published |
| **surface crate** | a shipping crate a program names in its own `Cargo.toml` |
| **fixture** | a small package that exists only so a test or a lane can build it |
| **invariant** | a property the code keeps at every moment, such as "the contract never names its implementation" |
| **lane** | one check of the repository, run as `cargo xtask <lane>`; `ci` runs the lanes every change must pass |

A contract crate is only worth having if it stays a contract. Picture three small, reasonable
changes:

- a helper in `crates/worldports` that calls `libc::getpid` "just for a log line";
- a doc comment in the contract that links to `worldports_host::Host` as an example;
- a test package added as a normal dependency of `worldports-host`, because it had a useful type.

Each compiles, and each quietly breaks the design. The first gives the contract a C library and a
system call, so a simulator that depends on the contract alone now links the real kernel. The
second makes the contract's documentation name one implementation, which is exactly what a
simulator in another workspace must never need. The third ships test code to every user of the
host crate. None of them is caught by a unit test, because each is about *where* code sits, not
what it does.

So the layout has rules, and the rules are checked by machine.

-----

## 2. The idea: three shipping crates, dependencies pointing one way

```text
   a program, generic over W: World            a simulator, or any world of your own
            │ names both, once                          │ names the contract only
            ▼                                           ▼
   ┌──────────────────────┐   depends on   ┌───────────────────────────────┐
   │ worldports-host      │ ─────────────► │ worldports  (the contract)    │
   │ Host, parts!, the    │                │ World, the parts' traits,     │
   │ clocks, the Libc*    │                │ value types, conformance      │
   │ parts, Kernel        │                │ #![deny(unsafe_code)], no libc│
   └──────────┬───────────┘                └──────────────┬────────────────┘
              │ depends on                                 │ optional feature `macros`
              ▼                                            ▼
   libc, childsafe, forkserver,             ┌───────────────────────────────┐
   thiserror (tokio, optional)              │ worldports-macros             │
                                            │ the proc macro behind sites!  │
                                            │ depends on syn, quote,        │
                                            │ proc-macro2 only: a leaf      │
                                            └───────────────────────────────┘

   tests/ and xtask/: depend on the shipping crates, never the other way round
     tests/world/world-tests     the one test binary, `world`, and the guide's doctests
     tests/world/fixtures/*      nostd, onedep, outside
     xtask                       the lanes, and the world-lint list's generator
```

Every arrow points from the more specific to the more general. Read it as three promises:

- **The contract never depends on its implementation**, not even as a dev-dependency, and never
  names it, not even in a doc link. A simulator depends on `worldports` alone and gets
  everything it needs.
- **The macro crate is a leaf.** It depends on the three standard proc-macro crates and nothing
  of worldports, so it can never form a cycle with the contract it serves.
- **Nothing under `tests/` is ever a normal or build dependency of a shipping crate.** Test code
  never ships.

An analogy: the contract is a building's published floor plan, and `Host` one builder's house
built to it. Other builders work from the plan alone, so the plan may never say "see the house on
the corner for details".

-----

## 3. How worldports does it

### 3a. The packages

| Package | Kind | What it is |
|---|---|---|
| `crates/worldports` | surface | the contract: `World`, its parts' traits, their value types, `Timestamp`, the kernel floor's values, and the conformance cases |
| `crates/worldports-host` | surface | the reference implementation: `Host`, `Parts`, `parts!`, the clocks, the parts over `std` and the system calls, child processes and workers, and the fork guard |
| `crates/worldports-macros` | macros | the proc macro behind `worldports::sites!`, reached only through it |
| `tests/world/world-tests` | tests | the repository's one test binary, `world`; the doctests of the contract's README, the repository's and this guide; and the `SimThreads` stand-in the compile-fail examples import |
| `tests/world/fixtures/nostd` | fixture | `Clock` and `Timestamp` built in a `#![no_std]` crate, for a bare-metal target |
| `tests/world/fixtures/onedep` | fixture | the README's program, with one line for each crate and one labelled call; the release scan's subject, with a feature per planted mistake |
| `tests/world/fixtures/outside` | fixture | a whole world, every part, built from the contract alone, its completion ring simulated in memory (chapter [17](17-conformance.md)) |
| `xtask` | binary | the lanes, and the world-lint list's generator, which reads `RAW_CALLS` from worldports-host (chapter [12](12-staying-in-the-world.md)) |

Every package under `tests/` is `publish = false` and versioned `0.0.0`, and is reached only as a
dev-dependency or by a lane. In both shipping crates `lib.rs` only re-exports: the code lives in
the modules below.

### 3b. Inside `crates/worldports`

| Module | Holds | Chapter |
|---|---|---|
| `prelude` | the traits a caller needs in scope, re-exported | [01](01-worlds.md) |
| `clock` | `Clock`; `Timestamp` (the deadline clock, never a date), `WallTime` and `WallClockId` (the calendar), `Ticks` and `TickRate` (the cycle counter) | [03](03-time.md) |
| `world` | `World` and its aliases, and one module per part: `descriptor`, `fs`, `env`, `os`, `shm`, `loader`, `random`, `threads` (with `Scheduled`, the atomic traits, `NoThreads` and the `Scheduler` hook), `net`, `processes`, `signals`; `stand_in` (the `No*` parts and `Never`); `fork`; `cells`; `site` and `tables` (the labelled calls and `sites!`); `flags`; `hand_back` (`HandBackError`, `Discard`); `fs_io` (`FileReader`, `FileWriter`) | [01](01-worlds.md) to [08](08-heterogeneous.md) |
| `kernel` | `KernelVersion`, `KernelTooOld`, the kernel release parser | [08](08-heterogeneous.md) |
| `conformance` | one function per rule, one module per part, using only the contract: `Breach`; `Forker` and `ChildEnd` for the cases that fork; `seam` (`Simulator`, `Program`, the run's program; `RunEnd`, `StoppedThread`, `Schedule`; `panic_text`); `sim` and `sim_trap`, the simulator-only cases; `case`, the timing checks on the world's clock; `loader_coherence`, `loader_set_coherence` and `fds_truncation`, the checks with their own errors | [17](17-conformance.md) |
| `__private` | what the macros' expansions name: the proc macro, `linkme` and the link section; hidden | |

### 3c. Inside `crates/worldports-host`

| Module | Holds | Chapter |
|---|---|---|
| `host`, `parts`, `foreign` | `Host`; `Parts` and `parts!`; `foreign_part!`, the macro that writes the impls a test's own part needs to sit beside `Host`'s parts in one `parts!` world | [01](01-worlds.md), [11](11-calls.md) |
| `clock` | `ProcessClock`, `SystemClock` (step-free, from the process's anchor), `ManualClock`, `TokioClock`; `counter`, the cycle counter's reads and its rate, discovered once per process outside any `Kernel` | [03](03-time.md) |
| `fs`, `env`, `os`, `shm`, `loader`, `random`, `net`, `live` | `StdFs` (its storage calls through its `Kernel`), `StdEnv` and `DlLoader` (each call told to its `Kernel`, then `std::env`'s or the dynamic linker's; `loader::list_object` writes the bytes of a library set's list object, and `loader::set` opens it from a memory file), `LibcOs` (each typed call between its kernel's `enter` and `leave`), `PosixShm`, `LibcRandom`, `LibcNet`; `Live`, `Host`'s endpoint and store: the client through which the program reaches its own services and data stores ([10](10-other-parts.md)) | [04](04-files.md), [05](05-net.md) `net::xdp` is `AF_XDP`: the UMEM and a socket's two halves, with `ring` (the program's end of a ring, over any memory, so the unit tests and loom run it) and `words` (a ring in its mapped region). |
| `threads` | `LibcThreads`, `LibcJoinHandle`, `LibcThread`; `word`, the mutex, condvar and barrier algorithms written once over a futex; `lock`, `LibcMutex`, `LibcCondvar`, `LibcBarrier`; the `Scheduled` impls of every host part | [13](13-threads.md) |
| `os::ring` | `LibcRing` over `io_uring`: `ledger` (the books, with no `unsafe`), `queue` (the program's end of each shared ring), `layout`, `prep` (an operation checked and encoded), `push`, `next`, `reap` (the completions and the drop's drain), `os_impl` | [06](06-ring.md) |
| `descriptor` | `HostDescriptor`, and its `AsDescriptor` impls for every host resource and std descriptor type | [08](08-heterogeneous.md) |
| `fork` | `HostForkGuard`, over the published `childsafe` crate | [16](16-fork.md) |
| `signals` | `LibcSignals`, `LibcSubscription`; `table`, the slot table's algorithm written over words; `handler`, the process's 64 slots, their guard on a wipe-on-fork page, and the handler | [07](07-processes-signals.md) |
| `processes` | `LibcProcesses`, `LibcChild`, the pipe ends, `SpawnPlan`; `reap`, a child's reap word written over a futex; `worker`, `enable_workers!` and the worker's trampoline over the published `forkserver` crate | [07](07-processes-signals.md) |
| `kernel` | `Kernel` and its hooks, `RawCall`, `RefusedCall`, `RAW_CALLS`, `Linux`, `DeviceLinux`, `TypedCall`, `Leaked`, `SiteObserver`; the running kernel, read once | [01](01-worlds.md) |
| `told_clock`, `observer`, `sandbox` | `ToldClock`, which tells the world's kernel each call of its clock; `Observer` and `observed!` (feature `test_util`), a test's view of every call, site and point; `Sandbox`, the real kernel that panics at the calls it denies | [11](11-calls.md) |
| `kept` | `Kept`, a set read and added to without a lock (the loader's tokens, names and open library sets) | |
| `linux` | the raw calls, one function per system call; private | |

Several algorithms (the futex locks, the signal table, a child's reap word, the ring's queues and
books) are written once over plain words, so the same code runs on the real atomics and, under
`--cfg worldports_loom`, on loom's emulated ones. *What goes wrong without that split:* a model
checker would check a copy of the algorithm, and the copy and the real code would drift.

### 3d. The invariants

Grouped by what they protect. Each names the lane or test that checks it, where one does.

**The boundary between contract and implementation**

- The contract never names an implementation: no item, doc or doc link in `crates/worldports`
  names worldports-host or a type of it (the `boundary` lane, which also refuses any normal
  dependency outside `thiserror`, `serde`, `worldports-macros` and `linkme`).
- No signature in the contract's public API names a real descriptor type (`OwnedFd`, `RawFd`, …)
  except `LibraryFd`'s own, so a double implements every signature without one (`boundary`,
  over the `public-api.txt` snapshot).
- The contract has no libc and `#![deny(unsafe_code)]`. Its only `unsafe` blocks are the labelled
  views of its `unsafe fn` contracts, which forward the caller's obligation unchanged (the
  `AF_XDP` token bursts among them: the tokens a container consumed are what the raw burst
  asks for), and the
  cells': their values' pointers, and the constructor in `.init_array` that maps the fork
  generation's wipe-on-fork page and registers the `pthread_atfork` child handler, declared with
  `extern "C"`. Each such item carries an `#[expect]`.
- worldports-host depends on the contract; the contract never depends on it, even as a
  dev-dependency (its README is doc-tested in world-tests instead).
- worldports-macros depends only on `syn`, `quote` and `proc-macro2`, and its call list equals
  the contract's call markers (a contract unit test).
- The fork crates, `childsafe` and `forkserver`, never depend on worldports, and the contract
  names none of their types.
- A conformance case reaches the world only through the contract (no implementation, no
  `unsafe`), so a simulator outside the workspace runs it on its own world; a fork is the
  caller's `Forker`.
- Every trait a world implements is open; the one sealed trait, `Discard`, marks the contract's
  own resource types.
- The contract's flag values are Linux's numbers as literals, and world-tests pins each against
  `libc`; the exceptions, `Interest`, `Readiness` and `StatusFlags`, are the contract's own bits,
  which a host maps.

**The scope: the kernel and the C runtime, and no other library**

- worldports covers the operating system as a process sees it: the kernel's interfaces (a system
  call, an ioctl, a netlink family, an io_uring operation), and the C runtime every process
  already has (threads, the environment, starting a process, the dynamic loader). It knows no
  other library: none of its functions, none of its types. Loading a library and recording a
  call into one are mechanisms that hold for any library; they are how a crate above worldports
  makes a library's calls world calls.
- A descriptor a library hands out is the library's (or the caller's `OwnedFd`) until
  `Os::adopt_fd` takes it in: before that the world does not know it and closes nothing. The
  crossings are in chapter [11](11-calls.md), section 3i.
- The test for any proposed addition is one question: *does the kernel itself, or the C runtime,
  expose this?* If it does, it is a call of a part. If a library exposes it, it belongs to the
  crate that binds that library, which declares the call there (`library_calls!`) and makes it
  through `World::call`.
- A device reachable both ways appears on both sides. *In:* an NVMe passthrough command on the
  ring is an `io_uring` operation on the kernel's own device node, so `os.nvme_identify` and the
  ring's passthrough operations are here. *Out:* a user-space NVMe driver is a library with its
  own functions and its own types, so no call of it is here, though it drives the same disk; a
  crate above worldports loads it with `loader.open` and records its calls.
- A library's name may appear as an example: `ibverbs.post_send` in a doc or a test is a name
  somebody might write, not something the crates know. What may not appear is a dependency on a
  library's binding crate, a declaration of one of its functions, a build script that links it,
  or its file's name in source that is not a test's (the `scope` lane, each with a planted
  mistake it must catch; every allowance on its lists has a reason, and one nothing uses fails).

**Zero cost on `Host`**

- `Host`, `StdFs`, `StdEnv`, `DlLoader`, `LibcOs`, `LibcNet`, `LibcProcesses`, `LibcSignals`,
  `PosixShm`, `LibcRandom` and `LibcThreads` over `Linux` are zero-sized (`const` assertions beside each type); a `Parts`
  world holds only its parts and its `Cells`.
- `LibcThreads`' lock and atomic types do not depend on its clock or kernel: `MutexOf<Host, T>`
  is `LibcMutex<T>`, and `AtomicOf<Host, V>` is std's atomic, for every `Host<C, K>` and `Parts`
  (chapter [13](13-threads.md) section 3e).
- No part call carries a check in a release build: the kernel floor is read by `Host::checked`,
  `World::check_kernel` (the world's own "is this kernel 7.0 or later?", which a library can ask
  of any world), and in debug builds by `Host`'s parts on a kernel older than 7.0; a seeded random generator by
  `Host::checked` only.
- A release build of a `Host` program links no site table and no site name, no fork-detection
  code unless it takes a fork guard, and no constructor of the fork crates unless it starts
  workers; it always links the cells' constructor and the fork handler that registers (the
  `release-scan` lane, each check with a planted build it must catch).

**What goes through `Kernel`** (chapter [01](01-worlds.md) section 3e)

- `LibcOs` and `PosixShm` reach the kernel only through their `Kernel`, except the waits and a
  ring's enters (each asks `Kernel::admits_real` first, and is told to `enter` and `leave`, once
  per wait), `futex_wake` and the facts read once (`page_size`, `cpu_features`), which are told
  and then go to the system, the fork guard and the workers, which are not told, and the
  descriptor-identity reads `fcntl_getfd_number` and `kcmp_file_number` (on `Linux` only).
- `LibcThreads` tells its kernel of every call: a lock, a park, a condition variable's wait or a
  barrier's is one call, whose waits on its word are told to nobody else.
- A resource's drop is told under its type's name (`LibcMapping::drop`, `LibcFd::drop`,
  `PosixRegion::drop`, `LibcJoinHandle::drop`, `LibcRing::drop`, `LibcChild::drop`), as a call that
  must run: `enter`'s answer is not read. A handle dropped in a forked child of the process that
  made it tells no kernel: it releases the child's copy straight through the system, and a ring
  or a child does nothing.
- `LibcProcesses` reaches it for every call but its waits (each asks `admits_real` first), its
  search of `PATH` (`std::fs`, admitted as `StdFile`) and the fork server's request.
- `StdFs` tells its `Kernel` of every call (`enter` and `leave`). The storage calls (positional
  I/O, `statx`, `fstat`, `fstatfs`, `fallocate`, `ftruncate`, `renameat2`, the `ioctl` reads,
  `futimens`, `fsync`, `fdatasync`, `sync_file_range`) are then `Kernel` methods; the whole-file and
  path calls are `std::fs`'s, and the other descriptor calls (locks, extended attributes,
  `open_by_handle_at`) the raw calls directly, each admitted as `StdFile`.
- `StdEnv` and `DlLoader` tell their `Kernel` of every call too. None is a `Kernel` method: the
  environment's are `std::env`'s, admitted as `StdEnv`, and the loader's the dynamic linker's,
  admitted as `DynamicLinker` (its read of the process's map as `StdFile`; the memory file of a
  library set is made with `Kernel` methods). `env.current_dir`, `loader.open` and
  `loader.open_set` can be refused; the others have no failure, so a refusal of one is a panic
  that names it. `LibcProcesses` reads a child's variables from its own environment, inside
  `processes.spawn`, and tells nobody of that read.
- Each call is told once, at the program's line, with nothing told of what it is made of: a `_by`
  form shares its plain call's body, below the telling. The
  conformance check `told_once` reads what a world's hooks heard of a program that makes each call
  at a site (world-tests' `told`).
- `LibcSignals` reaches the kernel through its `Kernel` for every call but `recv_by`'s wait (which
  asks `admits_real` first) and the table's guard page, mapped once per process.

**The waiting rule, scheduling and time** (chapters [02](02-waiting.md) to [15](15-simulation.md))

- No plain call of `Host` waits: every call on a descriptor passes a per-call no-wait flag or runs
  on a descriptor the world keeps non-blocking, which `fcntl_setfl` refuses to make blocking.
- Every part of a world is `Scheduled` by its `Threads`, a bound on each of `World`'s associated
  types; every host part is scheduled by `LibcThreads<_, _>` and `NoThreads`, and by no other.
- A `Timestamp` and a `WallTime` never convert into each other: no wait takes a `WallTime`, and
  `Timestamp` has no calendar form.

**The ring and the signals** (chapters [06](06-ring.md) and [07](07-processes-signals.md))

- A ring's slots stay mapped while any operation that may write them is in flight: its drop
  unmaps only once its books say nothing is, and otherwise keeps the ring (`Leaked::Ring`).
- A ring push writes no entry until every claim the operation carries is checked against the
  books, and a refused push hands the operation back whole; a slot is the kernel's only from its
  push to its operation's final completion.
- The signal handler reaches no `Kernel` and takes no lock: loads, compare-and-swaps and one
  `write(2)` of an eventfd the table never closes in the process that made it; in a forked child
  it touches nothing until the table is reset. Every `CLONE_VM` child starts with every signal
  blocked.

**Platforms**

- With `std`, both crates build on Linux, x86-64 and AArch64, only: anything else is a
  `compile_error!`. Without `std`, `Clock` and `Timestamp` build on bare metal (the `nostd`
  fixture).

**What the repository publishes**

- `crates/worldports/world-lint.toml` is generated, never edited: `RAW_CALLS` and the generator's
  table of ambient inputs make it, every denial names its door, every path it names that this
  machine can resolve resolves to an item of its kind, and clippy flags each line of a probe of
  denied inputs (`lint-list --check`, chapter [12](12-staying-in-the-world.md)).
- Each shipping crate packages only its sources, `README.md`, `CHANGELOG.md`, the two licence
  files and, for the contract, `world-lint.toml`; the crates' `CHANGELOG.md` and licences are
  copies of the root's (the `package` lane). This guide, under `docs/`, is in no package: it is
  read on GitHub, and its examples run as doctests of world-tests.
- The `names` lane is a pre-push scan of what a push publishes (the shipped files, the commits
  of `main`, of the current branch and of every tag, and those refs' names, tag messages and
  taggers) for local paths and for commit addresses that are not GitHub no-reply ones. A
  contributor has nothing to configure for it.
- No Rust source file in `crates/`, `tests/` or `xtask/` passes 750 lines (the `lines` lane).

-----

## 4. Usage

There is no Rust to run in this chapter; its usage is the lanes. **Before a change**, run the
whole set:

```text
cargo xtask ci
```

It runs, in order: `fmt`, `clippy` (every target and feature, warnings denied), `boundary`,
`scope`, `lint-list --check`, `part-table --check`, `onedep`, `misuse`, `test` (nextest over world-tests, then every doctest, this guide's
included), `doc` (warnings denied), `features` (each feature of each shipping crate on its own,
with cargo-hack), `nostd` (a bare-metal target), the AArch64 check, `deny` (licences and
advisories, with cargo-deny), `lines`, `package` and `release-scan`. Notice that the order puts
the cheap, likely failures first.

**To work on one area**, run its lane alone. `cargo xtask` with no lane lists them:

| Lane | Checks |
|---|---|
| `boundary` | the contract's dependencies, and no name of its implementation in its sources or public API |
| `scope` | no library but the C library: every manifest's dependencies against a list with a reason each, no binding crate (`*-sys`) or declared native library anywhere in the dependency tree, no `#[link]`, every foreign function one the C library defines, no build script that links (the loader tests' toy C libraries are allowed by their path), and no shared library's name in source outside tests but the C runtime's |
| `lint-list` | writes the world-lint list; `--check` refuses a stale one and runs the probe |
| `onedep` | the README's program alone, on the crates' default features, and its tests with `site_tables` |
| `release-scan` | the release binary of `onedep` holds no site table and no fork handlers, and each planted mistake is caught |
| `msrv` | the workspace builds on the minimum supported Rust, 1.100.0 |
| `hw` | the world tests, with the ones that read this machine's devices (`test_hw`) |
| `miri` | the crates' unit tests under Miri (nightly), and the cell store's races under 32 seeds |
| `docsrs` | the docs as docs.rs builds them (nightly) |
| `public-api` | each crate's public items against its `public-api.txt` (nightly); `--bless` rewrites the snapshot |
| `names` | the scan of what a push publishes; `names <branch>` adds a branch pushed by name |

**To add a new part call**, the files to touch follow the layout: the trait method (with its
default) in `crates/worldports/src/world/<part>`, its call marker in `site`, its row in the host's
`Kernel` if it is a system call, its raw call in `linux`, a conformance case in
`crates/worldports/src/conformance`, a run of that case in world-tests, and then
`cargo xtask lint-list` and `cargo xtask public-api --bless` to regenerate what is generated.

-----

## 5. Guarantees and limits

**The lanes guarantee**, on every change that passes `ci`:

- the contract's dependency list and its silence about its implementation;
- that no crate depends on, declares, links or names a library other than the C library;
- a world-lint list that matches the code and flags every probe line;
- that every doc example, this guide's included, compiles and runs;
- what each crate ships, and that its changelog and licences match the root's;
- what a release binary of a `Host` program links.

**They do not:**

- check the invariants no lane names (the `Kernel` coverage rules, the signal handler's
  restrictions, the ring's mapping rule) by machine as a whole; those are held by unit tests,
  loom tests and a model check of the ring's protocol;
- run the hardware tests (`hw`) or the nightly lanes (`miri`, `docsrs`, `public-api`) inside
  `ci`: run those by hand when a change touches what they check;
- check a dependency's own code beyond its licence and advisories.

-----

## 6. Checklist

- Does your change keep every arrow of the diagram in section 2 pointing the same way?
- Does any new item, comment or doc link in `crates/worldports` name worldports-host or one of its
  types? Then it belongs in the host crate, or must be said in the contract's own terms.
- Does a new system call go through `Kernel`, and is it in `RAW_CALLS`, so the lint list and a
  simulator's kernel learn of it?
- Did you regenerate the world-lint list and the public-API snapshot, rather than edit them?
- Does the kernel itself, or the C runtime, expose what you are adding? If a library does, it
  belongs in a crate above worldports.
- Does each new rule have a conformance case, so other worlds are held to it too?
- Is every source file still under 750 lines, and does `lib.rs` still only re-export?
- Did `cargo xtask ci` pass, and `hw` or `miri` where your change touches devices or `unsafe`?

-----

## 7. Further reading

- In this guide: [01 Worlds and their parts](01-worlds.md) for `Kernel`;
  [12 Staying in the world](12-staying-in-the-world.md) for the world-lint list;
  [17 Conformance](17-conformance.md) for the cases and the `outside` world.
- docs.rs: [worldports](https://docs.rs/worldports/0.3.0/worldports/),
  [worldports-host](https://docs.rs/worldports-host/0.3.0/worldports_host/),
  [`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html).
- The tools the lanes use: [cargo-hack](https://github.com/taiki-e/cargo-hack),
  [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), [nextest](https://nexte.st),
  [loom](https://github.com/tokio-rs/loom) and [Miri](https://github.com/rust-lang/miri).
- The repository's [CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md).
