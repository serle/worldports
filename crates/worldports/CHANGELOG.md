# Changelog

All notable changes to worldports, worldports-host and worldports-macros are recorded here, one entry per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/) with the 0.x rule: a minor version may break.

## [0.3.0] - 2026-12-11

> **Status: experimental.** Expect breaking changes in any 0.x release until 1.0.

0.3 widens the world from six parts to eleven, for code on a heterogeneous-compute host (GPUs,
RDMA NICs, DPUs, FPGAs, NVMe): `Net`, `Threads`, `Random`, `Processes` and `Signals` join
`Clock`, `Os`, `Fs`, `Env`, `Shm` and `Loader`, and `Os` gains a readiness poller and an
`io_uring` ring with NVMe passthrough. Every part follows one waiting rule, every world can run
one conformance suite, and the release ships a clippy list that keeps code inside the world.
0.3 is the sans-IO, caller-driven base; an async face over the same worlds comes later.

### Every part: one waiting rule

- A plain call never waits: it answers at once, with `Ok(None)` for "nothing yet". Its
  `_by(deadline)` form waits until a `Timestamp` on the world's own clock, and a deadline reached
  is `None`, never an error. `Host` keeps the rule with a per-call no-wait flag
  (`MSG_DONTWAIT`, `RWF_NOWAIT`) or a descriptor it keeps non-blocking; `fcntl_setfl` refuses to
  make a listening socket or an eventfd blocking, through any handle that names it, and the
  eventfd writes refuse a descriptor that is not an eventfd. An eventfd write is the one plain
  call the kernel gives no per-call no-wait flag: on an eventfd a library made and left blocking
  (a `LibraryFd`), it can wait while the count is within `n` of its maximum, as `LibraryFd` and
  `Os::eventfd_write` document. An accept never takes a library's descriptor.
- Every `_by` form takes a last look at its deadline: what landed as its wait timed out is
  answered, not "nothing yet". That holds for the descriptor and `Net` waits, for `Host`'s
  `Threads` waits (`join_by`, `park_by`, `lock_by`, `barrier_wait_by`), which read their futex
  word once more after a wait that timed out, and for `cached_by`, which reads the cell's value
  once more. A condvar notify is a hint, not a value: `condvar_wait_by` answers `None` at its
  deadline even if a notify landed then; the notify is passed on to another waiter, never lost,
  and the caller rechecks its condition as with any condvar.
- A call that consumes a resource and fails gives it back in a `HandBackError<T>` (`munmap`,
  `mmap_fixed`, a ring push).
- Handles that cannot survive a fork (the poller, the ring, a signal subscription, a child, a
  thread handle) answer `Forked` in a forked child, and their drop there leaves the parent's
  resource alone.

### Clock

- The clock never steps: `Clock::now` is a step-free `Timestamp` for deadlines and durations
  only, shown as `t+12.345678s`. Calendar time is a new type, `WallTime` (RFC 3339, `i64`
  nanoseconds, serde), read with `Os::clock_gettime(WallClockId)`.
- `sleep_by` and `sleep_by_async`; `Timestamp::ZERO`, `MAX`, `checked_sub`.
- The cycle counter: `ticks`, `ticks_ordered`, `tick_rate` (`Ticks`, `TickRate`): the TSC on
  x86-64, `CNTVCT_EL0` on AArch64, its rate discovered once and its invariance checked.

### Os

- The readiness driver: `Os::Poller` over epoll (`poller_create`, `poller_add`, `poller_modify`,
  `poller_delete`, `poller_wait`, `poller_wait_by`, `Token`, `Event`), and `poll`/`poll_by` over
  `PollEntry` (`Interest`, `Readiness`).
- The completion driver: `Os::Ring` over `io_uring`, built from a `RingConfig` (serde), with
  registered slots and receive pools, fixed files, `RingOp`s (receive, multishot receive, send,
  message send and receive, accept, connect, shutdown, read, write, fsync, `sync_file_range`,
  poll, timeout, cancel, nop), chains, `ring_enter_by`, and completions lent one at a time by
  `ring_next`. Slots and fixed files are generation-checked claims, never pointers.
- NVMe passthrough on the ring: `nvme_read`, `nvme_write`, `nvme_flush` and the `unsafe`
  `nvme_raw`, with `nvme_namespace` and `nvme_identify`.
- `cpu_features`: a `CpuFeatures` set of `CpuFeature`, every x86-64 and AArch64 feature std's
  detection names, read from CPUID or `AT_HWCAP`.
- Process identities as types (`Pid`, `Tid`, `Pgid`) and the calls on them (`gettid`,
  `getpgid`, `setpgid`, `process_exists`, `prctl_set_pdeathsig`, `prctl_set_name`); eventfds;
  `fcntl_setfl` and `StatusFlags`; `umask`, `page_size`; `Os::Pidfd`.
- The device floor: `DeviceFloor::BLUEFIELD` (Linux 6.8) for code on a DPU's Arm cores. Below
  7.0, each call that needs a newer kernel answers `Unsupported` carrying `BelowFloor`
  (`KernelFeature` names it), or takes its stated fallback.
- `Mapping`'s documentation says how to use a mapping of device registers: volatile
  register-width accesses only.

### Fs

- Positional I/O (`read_at`, `write_at`) and per-call flags (`read_at_with`, `write_at_with`:
  `DSYNC`, `NOWAIT`, `ATOMIC`); `reader` and `writer` adaptors for `std::io`.
- `statx` with times, attributes, direct-I/O alignment and atomic-write limits; `rename_at`
  (`NOREPLACE`, `EXCHANGE`); `sync_file_range`; `set_times`; `file_flags`; encryption policy and
  key status; more `fallocate` modes; `link_at` of an unnamed file.
- `Reach` and `Fs::reach`: whether a world's storage reaches a real device.

### Net (new)

- TCP, UDP, Unix stream and sequenced-packet sockets, descriptor passing, socket options,
  `sock_info`, messages with their metadata (ECN, GSO/GRO, receive and transmit stamps),
  batches, the error queue, and name lookups with a deadline (`resolve_by`).
- Interface and device facts: `interfaces`, `if_nametoindex`, `rtnl_getlink`, ethtool's
  `drvinfo`, `channels`, `ringparam` and `ts_info`, RDMA (`rdma_sys_get`, `rdma_dev_get`), DCB
  (`dcb_get`: PFC, ETS, app priorities), and a NIC's PHC, read only (`phc_open`, `phc_gettime`,
  `phc_offset`).
- `LibraryFd`: a vendor library's own descriptor, borrowed so every part can name it and the
  poller, `poll` and the ring can wait on it. In a simulated world, a library the world fakes
  hands out real open descriptors of the process too, which each part's `library_descriptor`
  maps back to the world's own. `AsSocket` and `AsPidfd`.
- The provided `_by` forms (built from the plain call and `poll_by`) look once more when their
  wait reaches the deadline, as `Host`'s own do: what arrived as the wait ended is answered, not
  `Ok(None)`. That look is the plain call, or for `tcp_connect_by`, which has none, a zero-wait
  `poll` for writable, so a handshake that completed as the wait ended answers the stream.

### Threads (new)

- `spawn`, `join`, `join_by`, `park_by`, the atomics (`Word`, `AtomicWord`, `AtomicFlag`,
  `AtomicPointer`), and a mutex, condition variable and barrier whose every wait has a deadline.
- `Scheduled<T: Threads>`: every part of a world is scheduled by its `Threads`, so a part that
  blocks in the kernel never sits beside a simulated `Threads`. The `Scheduler` hook
  (`set_scheduler`, `scheduler()`) lets a simulator take over the scheduling points, and its
  provided `init_began`/`init_ended` tell it which thread runs each cell's `init`, naming the cell
  by a `CellId` (its futex word's address and its value's type), so a wait on a cell is an edge of
  a simulator's wait-for graph.
- A load or store through a world atomic's `as_std` is no world call: no scheduling point, and
  no simulator sees it.
- `from_ptr` on `AtomicWord`, `AtomicFlag` and `AtomicPointer` views in place a word a device or
  a C library writes; `world-lint.toml`'s atomics reason names it as the route for such a word.

### Random (new)

- `Random::fill` (`getrandom`, never waiting), `next_u64`, and `stream(key)`, a reproducible
  ChaCha8 `RandomStream`.

### Processes (new)

- `Command` as plain data (serde): program, arguments, environment, directory, `Stdio`, process
  group, parent-death signal and `drop_within`. `spawn` over `pidfd_spawn`, `wait`/`wait_by`
  (`ExitStatus`), pipes with the waiting rule, the process's own `stdin`, and `exit`.
- Workers moved here: `fork_worker_by::<M>(&WorkerRequest, deadline)`, answered as a child.

### Signals (new)

- `subscribe`: a signal as a descriptor one wait can hold, with `recv`/`recv_by`. Sending:
  `kill`, `killpg`, `pidfd_send_signal`, `tgkill`, `raise`. Masks, dispositions, and the `unsafe`
  `sigaction` and `sigaltstack`. `Signal` shows and parses by name.

### Cells: values cached per world

- `World::cached(cell, init)` never waits (`None` while another thread runs `init`);
  `cached_by(cell, deadline, init)` waits until the deadline; `install` sets a value. A
  `WorldCell<T>` static is the key and a world's `Cells` (`PerWorld` or `PerProcess`) holds the
  values. A look from inside a cell's own `init` panics naming the type, where 0.2 deadlocked;
  a forked child keeps every finished value.

### Implementing a world

- The conformance suite (`worldports::conformance`, with `std`): one function per rule for
  every part, written against the contract alone, answering the first rule broken as a
  `Breach`. `Host` and `parts! {}` pass every case.
- The simulator seam: a `Simulator` runs a `Program` (a capture-free
  `fn(W, &str) -> Result<String, Breach>`, so a simulator can name it in a re-exec'd run process)
  under a seed with a text input of up to `longest_input()` (at least 64 KiB), and replays it
  from a printed `Schedule`. Every `RunEnd` (`Finished` with the program's output, `Failed`,
  `Panicked`, `Stopped`, `Crashed` by a signal) carries its seed and schedule (`seed()`,
  `schedule()`); a `StoppedThread` names a thread and its call (`part.call`, `trap.<name>` or
  `outside`), in start order with `main` first; `panic_text` renders a panic's payload alike in
  every simulator; and a `Schedule`'s `Debug` is its length and an FNV-1a digest. Eight
  simulator-only cases ship: `threads_sim_cached_wait`, `threads_sim_deadlock`, `sim_replay`,
  `sim_bounded_report`, `sim_trap_answers`, `sim_trap`, `sim_inputs_replay` and
  `sim_trap_fault`.
- Stand-ins for a part a world does not have: `NoFs`, `NoEnv`, `NoOs`, `NoNet`, `NoShm`,
  `NoLoader`, `NoRandom`, `NoThreads`, `NoProcesses`, `NoSignals`, and the resource `Never`.
  `NoOs` answers a futex wait at once, so it is right only beside `NoThreads`: a simulator gives
  its world an `Os` whose waits block in its scheduler.
- `Call` is open: a library implements it for its own entries (`<library>.<entry>`, such as a C
  library's), so a test world counts and faults them by entry. The prefixes of the contract's
  parts, and `trap`, are the contract's; `World::at` labels only the contract's calls.
- `Watched`, the word `spin_until_by` watches, is `#[non_exhaustive]`: a part reads it through
  `load`, never by matching on its kind, so a later kind of word (a device register) changes no
  part.
- `world-lint.toml`, shipped in the `worldports` package: clippy's `disallowed-methods`,
  `disallowed-types` and `disallowed-macros` for every call that goes around the world, each
  naming the door that replaces it. Merge it into a crate's `clippy.toml`. It denies the
  dynamic linker's raw calls too (`libc::dlopen`, `dlsym` and the rest of `dl*`, `libloading`'s
  `Library`), naming the `loader` doors.

### worldports-host

- The new parts over Linux: `LibcNet`, `LibcThreads`, `LibcRandom`, `LibcProcesses`,
  `LibcSignals`, and `LibcOs`'s `LibcPoller` and `LibcRing`; their `parts!` keys `net`,
  `threads`, `random`, `processes` and `signals`, and `cells` for the world's `Cells`.
- `Host::checked_on(DeviceFloor)` for a device's own processor, and `StartupError`, which also
  refuses an unseeded random generator. In debug builds, every accessor but `clock()` and
  `env()` checks the kernel.
- `Kernel` gains a row for every new system call, `admits_real(RawCall)`, which says which real
  calls and waits a kernel lets through, and `REACH`.
- `StdFs`'s `sync_all`, `sync_data`, `set_len`, `fstat` and `fstatfs` go through its kernel,
  between `enter` and `leave`, like its other storage calls: a kernel that faults
  `fs.sync_data` makes it answer the kernel's error (`EIO`), with no wrapper files part.
  `Kernel` gains the `fsync` and `fdatasync` rows (`RawCall::Fsync`, `RawCall::Fdatasync`), and
  `RAW_CALLS` rows for the five calls.
- A `LibcFd` marks its descriptor's kind once (when made, when adopted through
  `From<OwnedFd>`, or at the first call that checks it), so an eventfd write through it is one
  `write`. The check of an unmarked handle (an `as_fd()` view) reads `/proc/self/fdinfo`; without
  `/proc` it answers the `openat`'s error and changes nothing.
- `LibcProcesses<C, K, E: Env = StdEnv>` starts a child's variables from its environment `E`, and
  `parts!` hands it a clone of the world's `env`, so a world whose environment is replaced spawns
  children that see the replaced variables, not the process's (`with_env`, `env`).
- `wait_by` (also when another waiter was reaping the child), the Unix `connect_by` forms and
  `ring_enter_by` read the deadline before each look, so their `Ok(None)` means a look made once
  the deadline had passed found nothing. `resolve_by` looks at the lookup's status once more when
  its wait reaches the deadline; a deadline already passed when it is called still answers
  `Ok(None)` at once.
- A `LibcMapping` whose drop cannot unmap it (a run `mseal` sealed answers `EPERM`) tells its
  kernel, as the other drops that cannot release their resource do: `Leaked::Unmappable`
  carries the run and the `munmap`'s error.

- `foreign_part!` writes no `Scheduled` impl, as its documentation now says: the part states
  its own beside the macro. Its example is a world that compiles as one.

### worldports-macros

- The call markers of every new part, so `sites!` can label any call of the world.

### Documentation

- A teaching guide, `docs/guide/`, one chapter per area of the world: the problem each part
  solves, the idea with diagrams, how worldports does it, compiled examples, and the guarantees
  and limits. Its examples run as doctests. Its last chapter, the codemap and its invariants,
  replaces `ARCHITECTURE.md`, which is removed.

### Breaking changes from 0.2

- **The parts split.** Calls moved off `Os` to their own parts: the Unix sockets
  (`unix_pair`, `unix_bind`, `unix_connect`, `unix_accept`, `send_fds`, `recv_fds`) and
  `ethtool_drvinfo` to `Net` (`DrvInfo` is `EthtoolDrvInfo`); `kill` to `Signals`; `getrandom`
  to `Random::fill`; workers to `Processes`. `World` has new associated types (`Net`,
  `Processes`, `Signals`, `Random`, `Threads`) and `Os` new ones (`Pidfd`, `Poller`, `Ring`), and
  each of `World`'s types carries `+ Scheduled<Self::Threads>`: a hand-written part that never
  blocks writes `impl<T: Threads> Scheduled<T> for MyPart {}`.
- **Workers.** `Os::fork_worker(data, fds)` is `Processes::fork_worker_by::<M>(&WorkerRequest,
  deadline)`. `Worker`, `WorkerExit`, `WorkerOf`, `Os::Worker` and worldports-host's
  `HostWorker` are removed; a worker is a `Processes::Child`, and `WorkerMain` names its world.
- **Time.** `Timestamp` is no longer a calendar time: `Timestamp::EPOCH`, `parse_rfc3339`, its
  `FromStr`, RFC 3339 `Display` and serde `Deserialize` moved to `WallTime`, and
  `ParseTimestampError` is `ParseWallTimeError`. `Clock::block_until` is `sleep_by`,
  `sleep_until` is `sleep_by_async`. `Spawn` and `ClockJoin` are removed (`Threads::spawn`,
  `join_by`). `TokioClock::at` is removed. `ManualClock::at` keeps the calendar time as its
  `wall_anchor()`.
- **Waits.** `Os::futex_wait` is `futex_wait_by` (answering `Option<WaitEnd>`; `WaitResult` is
  removed); the spins are `spin_wait_by`, `spin_wait64_by` and `spin_until_by`; `Os::poll`
  takes `PollEntry` in place of `PollFd` and `PollFlags`, with no deadline beside `poll_by`.
- **Hand-backs and identities.** `GivenBack` is `HandBackError<T>` (`munmap`,
  `munmap_adjacent`, `mmap_fixed`). `ClonedPid` is `Pid` (`Pid::raw` is `as_raw`), `ClonedExit`
  is `ExitStatus`; `waitpid_wall` is a look beside `waitpid_wall_by`. `Os::fcntl_getfl` answers
  `StatusFlags`. `Signal::NONE` is removed (`Os::process_exists`).
- **Removed calls.** `Os::close` (dropping a descriptor closes it); `UnixSocket`,
  `Os::UnixSocket` and `LibcSocket` (`Net`'s socket types).
- **Files.** `Fs::File` no longer needs `Read`, `Write` or `Seek`: read and write by position, or
  through `Fs::reader` and `Fs::writer`. `StdFs` is `StdFs<K: Kernel = Linux>`.
- **Required items.** `Env::args_os`, `Descriptors::library_descriptor`, `Kernel::admits_real`
  and `Kernel::REACH` have no default.
- **The cache.** worldports-host's `Cache` is removed: `World::cached` takes a `WorldCell` and
  keeps its value in the world's `Cells`; the `parts!` key `cache` is `cells`
  (`cells: Cells::PROCESS` shares `Host`'s), and `Kept::push` is removed.
- **`Parts`** gains the type parameters `N` (net), `Ps` (processes), `Sg` (signals), `R`
  (random), `Th` (threads) and `Cs` (cell scope), with their fields: prefer `parts!`, which
  fills them.
- **`Host::checked`** answers `StartupError` in place of `KernelTooOld`.
- **`Kernel` rows.** `unix_pair`, `unix_bind`, `unix_connect`, `unix_accept` and
  `waitpid_wall` are replaced by the socket rows (`socket`, `bind`, `connect`, `accept4`, …) and
  `wait4`; `Linux`'s own `futex_wait`, `futex_wake` and `poll` are gone (the waits are the
  parts'); `Kernel::openat` replaces `Linux::openat`; `statx` and `fallocate` are `Kernel`
  methods; `Linux::linkat` takes the directory and the name. `Linux`'s own `fsync` and
  `fdatasync` are `Kernel` methods, and `RawCall::StdFile` no longer admits `StdFs`'s syncs,
  `set_len`, `fstat` or `fstatfs`: a kernel admits or overrides `Fsync`, `Fdatasync`,
  `Ftruncate`, `Fstat` and `Fstatfs`.

## [0.2.0] - 2026-12-10

> **Status: experimental.** Expect breaking changes in any 0.x release until 1.0.

worldports is two crates and a macro crate. `worldports` is the contract: the `World` trait, its
parts' traits and their value types, every trait open, with no implementation, no libc and no
system call. `worldports-host` is the reference implementation production runs on, and which a
test double or a simulator replaces. `worldports-macros` holds the proc macro behind
`worldports::sites!`. A program names the contract in its signatures and the host once, as its
root's default world.

### worldports, the contract

- `World`, with six parts and the program's own services: `clock()` (`Clock`, `Spawn`), `fs()`
  (`Fs`), `env()` (`Env`), `os()` (`Os`), `shm()` (`Shm`), `loader()` (`Loader`),
  `endpoint(port, addr)` and `store(table, url)`; and `check_kernel`, which answers `Ok(())`
  unless a world overrides it.
- Labelled calls: `w.at(site)` is a view with the one call its `Site<C>` was declared for, and
  `World::enter_site`, `leave_site` and `reach_point` are the hooks a simulator overrides around
  it; `Call`, `Point`, `Sites` and the `fs_calls`, `os_calls`, `env_calls`, `shm_calls` and
  `loader_calls` markers. A site of an `unsafe` call (`Loader::open`, `Os::clone_vm`, the IOMMU
  and DMA calls, `Os::process_madvise_discard`) has an `unsafe` view, with the part method's own
  `# Safety`.
- `sites!` (feature `macros`, on by default): a library's table of sites,
  `sites! { quotes.save: fs.sync_all, quotes.published: point }`, written as a module `sites`
  with one constant per site and the table `sites::TABLE`; every malformed row is refused at its
  token. In a build without `site_tables` a table is constants only, and a release binary carries
  no site name.
- `Sites::linked()` (feature `site_tables`, off): every `sites!` table the binary links, each
  row `(site, call entry)`, for a simulator to check the sites a test names. Empty without the
  feature and under Miri.
- Files: the whole-file calls, file handles and directory descriptors (`open`, `open_dir`,
  `open_at`, `link_at`, `unlink_at`, `stat_at`, `fstat`, `statx`, `set_len`, `fallocate`,
  `sync_all`, `sync_data`, `flock`, OFD locks, extended attributes, `open_by_handle_at`, links),
  and the contract's own `OpenOptions`.
- The environment: `var_os` and `vars`, with `var` and `temp_dir` derived from `var_os`.
- The system calls (`Os`): mappings and huge pages, memory policy, memfds and seals, descriptors,
  processes, limits, scheduling, futex waits and polls (deadlines as `Timestamp`s on the world's
  clock), Unix sockets with descriptor passing, devices, and `getrandom`.
- Shared regions (`Shm`), and the dynamic linker (`Loader`): loading by soname (`&CStr`),
  symbols, the object an address belongs to, and the whole link map (`link_map`). Its tokens,
  `Library` and `LoadedObject`, carry the `Issuer` of the loader that made them
  (`Issuer::fresh()`, unique in the process), which `Loader::issuer()` answers without a linker
  call. `Loader` is an `unsafe trait`: an implementation promises that every address a lookup
  answers is that name's real definition, at its declared type and ABI. `LoadFailure` tells a library found nowhere
  (`Absent`) from one found that did not load (`NotLoaded`). The `# Coherence` rules on `Loader`
  say how one loader's answers agree.
- `conformance::loader_coherence` (with `std`): checks any loader against those rules, with a
  `LoaderProbe` for the rules that need a library to look up (with its soname, rule 2's
  `in_process` clause too), and answers the rule it broke
  (`Incoherence`). The loader's default lookups refuse a token of another world.
- `FdsTruncated::map` and `FdsTruncated::rewrap`: a part forwarding `recv_fds` to another part
  makes the inner cut its own (`map_err(|e| FdsTruncated::rewrap(e, Mine))`), so a caller's
  downcast by its world's `FdOf<W>` finds it. `conformance::fds_truncation` checks any `Os`'s
  cut `recv_fds` for it (`CutIncoherence`).
- Every system call has a catalogue marker in `os_calls`, the `unsafe` ones included
  (`os.clone_vm`, `os.iommufd_map`, …), so a world can name each call by its entry.
- `World::cached` for a per-world fact: `init` may read another cached value and the world's
  parts, and a value is kept for the rest of the process, across a fork.
- Part-typed descriptors: `Descriptors` (what a part reads from a resource) and
  `AsDescriptor<P>` (what a resource is to part `P`); `World` states once which resources cross
  between its parts, so program code needs no bounds.
- Fork detection: `ForkGuard`, `Forked`, `ChildSafe<T, G>` and `Os::fork_guard`. Workers:
  `os.fork_worker::<M>(data, fds)` runs `M`'s `WorkerMain::main` in a new process; `Worker`,
  `WorkerStart`, `WorkerExit`, `WorkerError`.
- Every part call that can fail has a default answering `ErrorKind::Unsupported`, so a double
  implements only the calls its tests reach.
- Flag values are Linux's numbers, written as literals and pinned against libc in the tests;
  `makedev`.
- Time: `Clock` and `Timestamp` (both without `std`), `Spawn`, `ClockJoin` (`new` for an OS
  thread, `with_join` for a task the clock runs itself), `ParseTimestampError`.
- The kernel floor: `KernelVersion` and `KernelTooOld`.
- The aliases `FileOf<W>`, `DirOf<W>`, `FdOf<W>`, `MappingOf<W>`, `RegionOf<W>`, `WorkerOf<W>`,
  `ForkGuardOf<W>`, and a `prelude`.
- Features: `std` (default), `macros` (default, `sites!`), `site_tables` (the linked tables) and
  `serde` (`Deserialize` for `Timestamp`).

### worldports-host, the reference implementation

- `Host<C, K>`, the production world: zero-sized, a type and a constant of the same name, with
  `Host::checked()` refusing a kernel older than Linux 7.0, and `running_kernel`.
- `Kernel`, an `unsafe trait` (its `# Safety` states the answers an implementation promises),
  the system calls `Host`'s parts make, one method per call, each defaulting to the real call,
  with the hooks a typed call announces itself to (`enter` and `leave`, with a
  `TypedCall`: the call's catalogue entry and its arguments, written only when asked), a kept
  resource (`leak`, with `Leaked`), a descriptor handed out (`hand_over`) and a worker's kernel
  (`for_worker`); `RAW_CALLS` (`RawCalls`), the methods each typed call and each release may
  call; `Linux`, the trait with nothing overridden, whose methods, with its own file calls, are
  a typed system-call library; `SiteObserver`, the three site hooks. `Host::with_kernel(k)` and
  `Host::checked_with(k)` build the world over another kernel. `LibcOs<C, K>`, `PosixShm<K>` and
  their resources hold their kernel and release through it; every kernel parameter defaults to
  `Linux`.
- The parts: `StdFs`, `StdEnv`, `LibcOs<C>` (the system calls, reading deadlines on the world's
  clock), `PosixShm`, `DlLoader` (which answers only the library tokens it handed out), and
  `Live` for the program's own services.
- The clocks: `SystemClock`, `ManualClock`, `TokioClock` (feature `tokio`) and `ProcessClock`.
- `Parts` and `parts!`, which compose a world from the parts named and fill the rest with
  `Host`'s, the system calls reading the composed clock. Its `sites` slot is told the program's labelled
  sites (a kernel-backed part's kernel, so a fault declared on a site reaches it), and its `cache`
  slot (`Cache`) keeps the values `World::cached` caches: each world's own, so a value cached
  through a replaced part never reaches `Host`'s.
- `foreign_part!`, which writes the impls a test's own part needs to sit beside `Host`'s.
- `HostDescriptor`, with `FOREIGN`, which a system call answers with `EBADF` (`POLLNVAL` in a
  poll).
- `HostForkGuard` and `HostWorker`, over the forktools crates `childsafe` and `forkserver`, and
  `enable_workers!`. Three escape hatches name those crates' types
  (`HostForkGuard::into_inner`, `From<childsafe::ForkGuard>`, `HostWorker::into_handle`), so a
  breaking forktools release is a breaking worldports-host release. A program that never takes
  a fork guard links none of their code; one that takes a guard registers no fork handler and
  runs no constructor; only `enable_workers!` places a constructor.

### worldports-macros

- The proc macro behind `worldports::sites!`, reached through it: `worldports` pins this crate
  exactly, and it has no API of its own. It depends on `syn`, `quote` and `proc-macro2` only.

## [0.1.0] - 2026-12-09

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0. If you depend on it now, pin an exact
> version (`worldports = "=0.1.0"`).

The first release, of `worldports` alone: `worldports-host` is new in 0.2.0. A program can
store a world, read time, its environment and whole files through it, and a test can replace any
of them.

### Added

- `World`, the trait of a world, with three parts: `clock()`, `fs()` and `env()`, and the kernel
  check `check_kernel()`.
- `Host`, the production world: zero-sized, a type and a constant of the same name, with
  `Host::new()`, `Host::checked()` (refuses a kernel older than Linux 7.0) and
  `Host::<C>::default()` for another process clock.
- `Parts`, a world composed from parts with public fields, `Parts::host()`, and the `parts!`
  macro, which fills every part not named with `Host`'s.
- `worldports::prelude`: the traits a program needs in scope to call the parts' methods
  (`World`, `Clock`, `Spawn`, `Fs`, `Env`), and nothing else.
- Time: `Clock` (builds without `std`), `Spawn`, `ClockJoin`, `ProcessClock`,
  `SystemClock` (the wall clock, with deadlines waited in real time), `ManualClock`, `Timestamp`
  (builds without `std`; RFC 3339 text, refusing dates that do not exist and offsets past
  `±23:59`) and `ParseTimestampError`.
- Files: `Fs` with the whole-file calls `read`, `read_to_string`, `write`, `read_dir`,
  `metadata`, `create_dir_all`, `remove_file` and `rename`; `StdFs`; `DirEntry`, `Metadata`,
  `FileKind` and `FileId`, each with a public constructor.
- Environment: `Env` with `var`, `var_os`, `vars` and `temp_dir`; `StdEnv`.
- The kernel floor: `KernelVersion` and `KernelTooOld`.
- Features: `std` (default) and `serde` (`Deserialize` for `Timestamp`).

[0.3.0]: https://github.com/serle/worldports/compare/worldports-v0.2.0...worldports-v0.3.0
[0.2.0]: https://github.com/serle/worldports/releases/tag/worldports-v0.2.0
[0.1.0]: https://crates.io/crates/worldports/0.1.0
