# Changelog

All notable changes to worldports, worldports-host and worldports-macros are recorded here, one entry per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/) with the 0.x rule: a minor version may break.

## [Unreleased]

### Changed

- The clock never steps. `Clock::now` answers a `Timestamp` on a step-free line from the
  process's anchor (`SystemClock` reads `CLOCK_MONOTONIC`), for deadlines and durations only;
  `Timestamp` keeps its arithmetic, gains `ZERO`, `checked_sub` and `- Duration`, and shows as
  `t+12.345678s`, never a date.
- `Clock::block_until` is `sleep_by`, and the async `sleep_until` is `sleep_by_async`.
- `ManualClock::at(rfc3339)` starts the clock at its anchor and keeps the calendar time as its
  `wall_anchor()`; `TokioClock::at` is removed (`TokioClock::starting` stays).
- Every wait follows one rule: the plain verb never waits and answers `Ok(None)` for "nothing
  yet"; its `_by(deadline)` form waits until a `Timestamp` on the world's clock, and a deadline
  reached is `None`, never an error. `Os::futex_wait` is `futex_wait_by` (answering
  `Option<WaitEnd>`: `Woken`, `Changed`, `Interrupted`), the spins are `spin_wait_by`,
  `spin_wait64_by` and `spin_until_by` (whose `done` answers `Option<T>`), and `Os::poll` takes
  no deadline beside `poll_by`; both answer `Option<NonZeroUsize>`.
- `Os::poll` takes `PollEntry` (an `Interest` asked, a `Readiness` reported) in place of `PollFd`
  and `PollFlags`; a foreign resource reads `ERROR` at once, and `EDGE` or `ONESHOT` is refused.
- A call that consumes a resource and gives it back on failure answers `HandBackError<T>` (the
  error and the value) in place of a tuple: `munmap`, `munmap_adjacent`, `mmap_fixed`.
- Process identities are their own types: `Pid`, `Tid` (`gettid`) and `Pgid`, each a
  `NonZeroI32` with `from_raw` and `as_raw`; `ExitStatus` (`Exited`, `Signalled`).
  `waitpid_wall` takes the `Pid` `clone_vm` answered and is a look (`Ok(None)` while the helper
  runs), beside `waitpid_wall_by`.
- `Os::fcntl_getfl` answers `StatusFlags` (the crate's own bits and an `AccessMode`).
- `Fs::File` no longer needs `Read`, `Write` or `Seek`: a file is read and written by position
  (`Fs::read_at`, `Fs::write_at`), and `Fs::reader` and `Fs::writer` hand out `std::io` adaptors
  (`FileReader`, `FileWriter`) that keep their own position.
- A world's `Os::Pidfd` crosses to its files part, as `Fd` does.
- `Kernel::admits_real(RawCall)` is required: a kernel says which real calls and real waits it
  lets through. `Linux` admits all; a refused call answers `Unsupported` wrapping `RefusedCall`,
  and a refused wait with no error panics naming the call. `RAW_CALLS` rows name `RawCall`s,
  and `RawCalls::of::<C>()` takes a call marker.
- `Kernel::openat` replaces `Linux`'s own `openat`, with the same arguments.
- Each of `World`'s associated types carries `+ Scheduled<Self::Threads>`, and `Parts` repeats
  the bounds on its `World` impl: every part a world names must implement `Scheduled` for the
  world's `Threads`. A hand-written part writes `impl<T: Threads> Scheduled<T> for MyPart {}` if
  it never blocks a thread. Every host part is scheduled by `LibcThreads<_, _>` and `NoThreads`.
- `Host::checked` and `Host::checked_with` answer `StartupError` (`KernelTooOld`, or
  `RandomUnseeded` when `getrandom(GRND_NONBLOCK)` answers `EAGAIN`) in place of `KernelTooOld`.
- `StdFs` is `StdFs<K: Kernel = Linux>` (the value `StdFs` is the one over `Linux`): its
  storage calls go through `K`, each a typed call between `enter` and `leave`. `Fs::link_at` of
  an unnamed file links it by its descriptor (`linkat` with `AT_EMPTY_PATH`), never through
  `/proc`. `Linux`'s own `statx` and `fallocate` are now `Kernel` methods; `Linux::linkat` takes
  the directory and the name.
- `Statx` derives `Default`.
- `Parts` gains the type parameter `Th: Threads` (default `LibcThreads<C>`) and the field
  `threads`, before `X`; its clock needs only `Clock`.
- `Parts` gains the type parameter `N: Net` (default `LibcNet<C>`) and the field `net`, after
  `os`; `parts!` takes the key `net`.
- Unix sockets moved from `Os` to `Net`: `Os::unix_pair`, `unix_bind`, `unix_connect`,
  `unix_accept`, `send_fds` and `recv_fds` are `Net::unix_seqpacket_pair`,
  `unix_seqpacket_listen`, `unix_seqpacket_connect`, `unix_seqpacket_accept`, `send_fds` and
  `recv_fds`, each a look answering `Ok(None)` for "nothing yet" beside its `_by` form. A cut
  `recv_fds` carries `FdsTruncated<ReceivedFdOf<W>>`, and `conformance::fds_truncation` takes the
  world.
- `Os::ethtool_drvinfo` moved to `Net::ethtool_drvinfo`, and `DrvInfo` is `EthtoolDrvInfo`; an
  interface the namespace cannot see answers `NotFound`.
- `Descriptors::library_descriptor` is required: each part says what it reads from a library's
  descriptor.
- A world's `Fs::File`, `Os::Fd`, `Os::Pidfd` and `Shm::Region` cross to its network.
- The `Kernel` rows `unix_pair`, `unix_bind`, `unix_connect` and `unix_accept` are `socket`,
  `socketpair`, `bind`, `listen`, `accept4`, `connect`, `sendto`, `recvfrom`, `getsockname`,
  `getpeername`, `shutdown`, `setsockopt` and `getsockopt`; `send_fds` and `recv_fds` never wait.
- `Os::kill` moved to `Signals::kill`; `Signal::NONE` is removed (`Os::process_exists` is the
  check). `Os::clone_vm`'s helper starts with every signal blocked.
- Workers moved from `Os` to the `Processes` part: `Os::fork_worker(data, fds)` is
  `Processes::fork_worker_by::<M>(&WorkerRequest, deadline)`, answering the worker as a child
  (`Processes::Child`) and its output as a pipe (`ChildPipes`), or `Ok(None)` when the deadline
  passed before it was asked for. `WorkerMain` is over a `Processes` and names the world its
  `main` is given (`type World`, built fresh in the worker); a request's descriptors are found at
  the numbers it gives them (`ChildFd`), and its `drop_within` bounds the child's drop.

- `World::cached` keeps its values in cells: a `WorldCell<T>` static is the key, and a world's
  `Cells` (`Cells<PerProcess>` for `Host`, `Cells<PerWorld>` for a composed world's own) holds
  the values. `cached(cell, init)` never waits: it answers `None` while another thread runs
  `init`. A look from inside the cell's own `init` panics, naming the type, where 0.2 deadlocked.
  `World::cached_by(cell, deadline, init)` waits on the world's futex until the deadline, and
  `World::install(cell, value)` sets a value and always answers. Every `World` implements the
  three by forwarding to its `Cells`, whose world-taking methods are bound by
  `Scheduled<W::Threads>`. A forked child keeps every done value, runs `init` again for a cell
  another thread of the parent was initialising, and keeps a cell the forking thread was
  initialising as its own: a `pthread_atfork` child handler, registered at load, re-marks it.
  A child of `clone`, `_Fork` or `vfork` calls `enter_forked_child` first.
- `Parts` takes a last parameter, `Cs: CellScope = PerWorld`, with the field `cells` and
  `with_cells`; the `parts!` key `cache` is `cells` (`cells: Cells::PROCESS` shares `Host`'s).

### Added

- `world-lint.toml`, shipped in the contract's package: clippy's `disallowed-methods`,
  `disallowed-types` and `disallowed-macros` for every call that goes around a world, generated
  from `RAW_CALLS` and the table of ambient inputs, each denial's reason naming its replacement.
  A crate whose code must stay inside the world merges its keys into its `clippy.toml`.
- `Mapping`'s documentation says how to use a mapping of a device's registers: volatile
  register-width accesses only, and no `zero`, `madvise` or `mlock`.
- The scheduler hook: `Scheduler` (`point`, `block`, `wake_all`), installed per thread with
  `set_scheduler` (answering the hook it replaces) and read with `scheduler()`. A simulated
  `Threads` installs it on every thread it runs. `Cells` makes a scheduling point when it claims a
  cell, answers `None`, ends an `init` and installs, never on the read of a done cell. On a
  thread with a hook, `ManualClock::now` is a scheduling point and `sleep_by` blocks in the
  scheduler; `advance` and `advance_to` wake the sleepers through the hooks the clock keeps.
- The conformance seam, with `std`: `conformance::Simulator` (`run` under a seed, `replay` of a
  `Schedule`, `report_within`, `simulated_time_within`), `RunEnd` (`Finished`, `Panicked`,
  `Stopped`) and `StoppedThread`; `Schedule` (`new`, `as_bytes`) prints as hex and reads back
  with `FromStr` (`ParseScheduleError`). The first simulator-only case is
  `threads_sim_cached_wait`.
- The conformance suite, with `std`: one function of the contract per case, for every part,
  which any world runs on itself and which answers `Ok(())` or the first rule broken as a
  `Breach` (the case, the call, what the world answered). The clock (`clock_never_backwards`,
  `sleep_by_deadline`, `wall_time_is_wall`), the files (`fs_round_trip`,
  `fs_missing_is_not_found`, `fs_rename`, `rename_noreplace`, `positional_shared`), the
  randomness (`random_fills`), the system calls (`os_umask`, `os_page_size`, `process_identity`,
  `eventfd_counter`, `setfl_nonblock`, `setfl_keeps_nonblocking`, `futex_deadline`, `spin_deadline`, `poll_shape`,
  `poller_level_and_edge`, `os_nothing_yet_is_none`, `os_deadline_is_none`), the network
  (`connect_refused`, `accept_shape`, `orderly_close`, `empty_recv_is_made`, `loopback_stream`,
  `unix_backlog_full`, `datagram_truncation`, `net_nothing_yet_is_none`,
  `net_deadline_is_none`), the threads (`threads_spawn_join` to `threads_atomic_counts`), the
  child processes (`child_status`, `processes_nothing_yet_is_none`, `wait_deadline`,
  `missing_program`, `command_path`, `pipe_round_trip`, `pipe_broken`, `readable_on_exit`,
  `process_group`), the signals (`subscribe_and_raise` to `subscribe_race`) and the ring
  (`push_hands_back`, `ring_enter_deadline`, `ring_no_buffers`, `ring_registered_descriptor`,
  `ring_index_reuse`, `ring_cancel`, `ring_foreign_claim`). Every `_by` call is checked against
  a deadline on the world's clock, and the byte calls' non-blocking rule on a descriptor made
  blocking first. The cases that fork (`threads_fork_guarded`, `child_after_fork`,
  `subscription_after_fork`, `ring_forked`) take a `Forker`, the caller's way to run a check in
  a forked child, and fail with `Breach::Child` unless the child's check passed.
- The `Signals` part: `World::signals`, and `Signals` with `subscribe` (a `Subscription` readable
  while a delivery waits), `recv`/`recv_by` (a count, at least one), `disposition`, `ignore`,
  `kill`, `killpg`, `pidfd_send_signal` (a child or a pidfd: `AsPidfd`), `tgkill`, `raise`,
  `pthread_sigmask`, and the `unsafe` `sigaction` and `sigaltstack`; `SignalSet`, `MaskHow`,
  `Disposition`, `SigAction`, `SigHandler`, `SigActionFlags`, `AltStack`, `SubscriptionOf`,
  `NoSignals` and the `signals.*` call markers. On the host, `LibcSignals` (a view of `LibcOs`),
  `LibcSubscription` over a process-wide table of 64 slots, the handler and its fork guard on a
  wipe-on-fork page, the `parts!` key `signals`, the `Kernel` rows `sigaction`, `sigaltstack`,
  `pthread_sigmask`, `killpg` and `tgkill`, and `Leaked::Subscription`.
- `LibcPidfd`, `Host`'s `Os::Pidfd`: a pidfd is its own type, the descriptor signals take.
- The `Processes` part: `World::processes`, and `Processes` with `spawn(&Command, &[ChildFd])`,
  `wait`/`wait_by` (answering `ExitStatus`), `pid`, the pipes' `read`/`read_by` and
  `write`/`write_by`, the process's own `stdin` (a non-blocking reader of whatever kind it is),
  `exit`, and `fork_worker_by`. `Command` is plain data: the program (searched on `PATH`), its
  arguments, `CommandEnv`, directory, `Stdio` streams (`Inherit`, `Null`, `Pipe`),
  `ProcessGroup`, a parent-death `Signal` and `drop_within`; `ChildPipes`, `WorkerRequest`. A
  child dropped while it runs is killed and reaped within its bound. The aliases `ChildOf`,
  `PipeReaderOf`, `PipeWriterOf` and `InheritedFdOf`; the stand-in `NoProcesses`; the call
  markers `processes.*` and their `RAW_CALLS` rows.
- `Signal`, a signal's number shown by its name (`TERM`, `RTMIN+2`), and read back from it with or
  without `SIG`.
- worldports-host: `LibcProcesses` (a cast of `LibcOs`, zero-sized over `Linux`) with
  `LibcChild` (a pidfd, reaped once however many threads wait), `LibcPipeReader`,
  `LibcPipeWriter` and `SpawnPlan`; the `processes` key of `parts!` and `Parts`' `processes`
  slot. The spawn is `pidfd_spawn`, or a written-out `clone` with `CLONE_PIDFD` for a command
  with a parent-death signal. `Kernel` rows `pidfd_spawn`, `pidfd_getpid`, `pipe2`, `waitid`,
  `pidfd_get_info`, `pidfd_send_signal` and `exit`.
- The device floor's `PidfsIdentity` and `PidfdExitInfo`: below 6.9, `Fs::statx` of a pidfd is
  `Unsupported` with `BelowFloor`, for every pidfd would name one inode; below 6.15, a worker's
  wait is, at once, for the fork server reaps it and only the pidfd's exit information tells.
- `WallTime`, the calendar time: nanoseconds since the Unix epoch in an `i64` (1677 to 2262),
  RFC 3339 text with nine fraction digits, `FromStr`, serde's `Deserialize` (feature `serde`);
  `ParseWallTimeError`; `WallClockId` (`Realtime`, `Tai`).
- `Os::clock_gettime(WallClockId) -> WallTime`, the wall clock, with its `Kernel` row, call marker
  `os.clock_gettime` and `RAW_CALLS` entry.
- The cycle counter on `Clock`: `ticks`, `ticks_ordered`, `tick_rate`; `Ticks`, `TickRate`,
  `TickRateError`. `SystemClock` reads `rdtsc` (`lfence; rdtsc` ordered), discovers the rate once
  (CPUID invariance, the `tsc` clocksource, the perf page or a 10 ms bracketed paired read
  against `CLOCK_MONOTONIC_RAW`), and checks `PR_GET_TSC` on every `tick_rate` call.
- `Os` calls: `fcntl_setfl` (one `StatusFlag`), `eventfd` (`EventfdFlags`), `eventfd_read`,
  `eventfd_write` and their `_by` forms, `getpgrp`, `getpgid`, `setpgid`, `process_exists`,
  `prctl_set_pdeathsig`, `prctl_set_name`, `umask`, `page_size` and `cpu_features`,
  each with its marker; the `Kernel` rows `eventfd2`, `read`, `write`, `openat`, `getpgid`,
  `getpgrp`, `setpgid` and `wait4`.
- `CpuFeatures`, a set on one `Arch`, and `CpuFeature`, every x86-64 and AArch64 feature std's
  detection names (149, one byte; `X86Aes`, `Aarch64Aes`, `X86Sm4` and `Aarch64Sm4` for the two
  shared names); `CpuFeature::parse(Arch, &str)` with `UnknownFeature`;
  `CpuFeatures::from_features(Arch, ..)` with `ForeignFeature`; `CpuFeatures::leaf` (a CPUID
  leaf) and `CpuFeatures::hwcap` (the `AT_HWCAP` and `AT_HWCAP2` words), and
  `CpuFeatures::from_hwcap`, the AArch64 features those words report as std's detection reads
  them. `LibcOs::cpu_features` reads CPUID on x86-64 and `getauxval(AT_HWCAP, AT_HWCAP2)` on
  AArch64.
- On AArch64, `SystemClock`'s `ticks` reads `CNTVCT_EL0`, `ticks_ordered` puts an `isb` before
  it, and `tick_rate` reads `CNTFRQ_EL0`.
- `Reach` and `reaches_real_device`: whether a world's storage reaches a real device, a claim of
  "simulated" bound to its type. `Kernel::REACH` (required) and `Fs::reach` (required);
  `RawCall::StdFile`, which `StdFs` asks before each call over `std::fs`.
- The device floor: `DeviceFloor` (`BLUEFIELD`, Linux 6.8), `Kernel::floor`, `DeviceLinux`,
  `Host::checked_on`, `KernelFeature`, and `BelowFloor`, the `Unsupported` payload of a call
  above the floor, read back with `BelowFloor::of`; `KernelVersion::check_release_against`.
- `Timestamp::MAX`.
- `Env::args_os` (required) and `Env::current_dir` (`Unsupported` unless a part overrides it).
- `HandBackError<T>`, with `into_value`, and the sealed `Discard`.
- `RawCall`, one name per `Kernel` method and per wait, and `RefusedCall`.
- The `Random` part: `World::random`, `Random::fill` (the one kernel call, `getrandom` with
  `GRND_NONBLOCK`, never waiting), `next_u64` and `stream(key)`; `RandomStream`, a `ChaCha8`
  stream that is a function of its seed; `LibcRandom` (zero-sized over `Linux`), the `parts!`
  key `random`, the call markers `random_calls` and the `RAW_CALLS` row `random.fill`.
- The `Threads` part: `World::threads`, `Threads` (`spawn`, `join`, `join_by`, `park_by`,
  `unpark`, `yield_now`, `spin_hint`, the mutex's `lock` and `lock_by`, `condvar_wait_by` and the
  notifies, `barrier_wait_by`), with the atomics as associated types; `Word`, `AtomicWord`,
  `AtomicFlag` and `AtomicPointer` (std's method sets, implemented for std's atomics, plus
  `from_ptr` and `as_std`); the aliases `AtomicOf`, `AtomicBoolOf`, `AtomicPtrOf`, `MutexOf`,
  `MutexGuardOf`, `CondvarOf`, `BarrierOf`, `JoinHandleOf` and `ThreadOf`; the marker
  `Scheduled<T: Threads>`; the call markers `threads_calls`.
- `LibcThreads` (zero-sized over `Linux` and `SystemClock`, lent from `Host`'s system calls):
  std's threads, std's atomics, and `LibcMutex`, `LibcCondvar` and `LibcBarrier`, each a futex
  word waited on with a deadline; `LibcJoinHandle` joins with a deadline through the thread's
  done word and its thread pidfd, and a handle dropped while its thread runs reports
  `Leaked::Detached`. The `parts!` key `threads`; the `Kernel` rows `pidfd_open_thread` and
  `sched_yield`; the admission `RawCall::Clone3`; the `RAW_CALLS` rows `threads.join`,
  `threads.join_by`, `threads.spawn`, `threads.yield_now`, `LibcJoinHandle::drop` and the
  started thread's own.
- The files part's storage calls: `Fs::read_at_with` and `write_at_with` (`RwFlags`: `DSYNC`,
  `NOWAIT`, `ATOMIC`; a `NOWAIT` read of uncached data answers `Ok(None)`), `rename_at`
  (`RenameFlags`: `NOREPLACE`, `EXCHANGE`), `file_flags` (`FileFlags`), `encryption_policy`
  (`EncryptionPolicy`, `EncryptionKey`) and `encryption_key_status` (`KeyStatus`), `set_times`
  (`FileTimes`, `FileTime`), `sync_file_range` (`SyncRangeFlags`), each with its call marker; the
  `Kernel` rows `pread`, `pwrite`, `preadv2`, `pwritev2`, `statx`, `fallocate`, `renameat2`,
  `ioctl_getflags`, `ioctl_get_encryption_policy`, `ioctl_get_encryption_key_status`, `utimensat`
  and `sync_file_range`, and their `RAW_CALLS` rows.
- `Statx`'s attributes, times and storage facts: `attributes` and `attributes_mask`
  (`StatxAttributes`), `atime`, `mtime`, `ctime`, `btime` (`WallTime`; a time outside its range
  leaves its mask bit clear), `dio_mem_align`, `dio_offset_align`, `dio_read_offset_align`,
  `atomic_write_unit_min`, `atomic_write_unit_max`, `atomic_write_unit_max_opt` and
  `atomic_write_segments_max`, with the mask bits `ATIME`, `MTIME`, `CTIME`, `BTIME`, `DIOALIGN`,
  `WRITE_ATOMIC` and `DIO_READ_ALIGN`.
- `FallocateFlags::{COLLAPSE_RANGE, INSERT_RANGE, UNSHARE_RANGE, WRITE_ZEROES}`.
- The stand-ins: `NoFs`, `NoEnv`, `NoOs`, `NoShm`, `NoLoader`, `NoRandom` and `NoThreads`, each
  scheduled by every `Threads`, and `Never`, the resource none of them makes.
- `StartupError`, and the startup check of a seeded random generator.
- The `Net` part: `World::net`, and `Net` with TCP (`tcp_socket`, `tcp_listen`, `tcp_accept`,
  `tcp_connect_start`, `tcp_connect_by`), UDP (`udp_bind`, `udp_connect`), Unix stream and
  sequenced-packet sockets (listen, connect, accept and pair), bytes (`send`, `recv`, `send_to`,
  `recv_from`), descriptors passed (`send_fds`, `recv_fds`), a received descriptor checked to be a
  socket (`received_socket`, `socket_of` and `SocketView`), `setsockopt` (`SockOpt`), `sock_info`
  (`SockInfo`, `TcpInfo`), `take_error`, `local_addr`, `peer_addr`, `shutdown`, `poll` and
  `poll_by`, `stats`, messages with their metadata (`send_msg`, `recv_msg`: destination and
  source, ECN, GSO and GRO, receive stamps, truncation), batches (`send_batch`, `recv_batch`),
  transmit stamps from the error queue (`recv_errqueue`), name lookups with a deadline
  (`resolve_by`), and the interface and device facts, each by name: `interfaces`,
  `if_nametoindex`, `rtnl_getlink`, `ethtool_drvinfo`, `ethtool_channels`, `ethtool_ringparam`,
  `ethtool_ts_info`, `rdma_sys_get`, `rdma_dev_get`, `dcb_get`, and a card's clock read-only
  (`phc_open`, `phc_gettime`, `phc_offset`, the handle type `Net::Phc`). An interface the
  caller's namespace cannot see answers `NotFound`. Each plain call a look answering `Ok(None)` for "nothing yet", each `_by` form
  provided. Their values: `NetAddr`, `IpFamily`, `Ecn`, `SendMeta`, `SendMsg`,
  `RecvMeta`, `RecvMsg`, `PhcTime`, `TxStamp`, `TimestampFlags`, `MtuDiscover`, `Shutdown`,
  `SocketKind`, `SocketDomain`, `NetStats`, `Interface`, `InterfaceAddr`, `Link`, `OperState`,
  `EthtoolDrvInfo`, `EthtoolChannels`, `EthtoolRingParam`, `EthtoolTsInfo`, `RdmaSys`, `RdmaDev`,
  `RdmaPort`, `Dcb`, `DcbEts`, `DcbPfc`, `DcbApp`, `PhcOffset`. The aliases `TcpOf` to `ReceivedSocketOf`, the call
  markers `net_calls`, and `NoNet`.
- The readiness driver on `Os`: `Os::Poller`, `poller_create`, `poller_add`, `poller_modify`,
  `poller_delete`, `poller_wait` (a look) and `poller_wait_by`, with `Token` (the caller's number)
  and `Event` (a token and its `Readiness`). A poller is itself a descriptor, so a poller can be
  added to another; in a forked child each call on it answers `Forked`.
- The completion driver's books on `Os`: `Os::Ring`, `ring_setup` (from a `RingConfig`, which
  reads from YAML), `ring_register` and `ring_unregister` of a fixed file, `ring_recv_group` and
  `ring_new_recv_group`, `ring_take_slot`, `ring_fill`, `ring_fill_at`, `ring_set_len`,
  `ring_slot_bytes_mut`, `ring_give_back` and `ring_stats` (`RingStats`). A slot and a fixed
  file are claims (`Slot`, `FixedFile`) holding no pointer: each names its ring, its index and a
  generation, so a claim of another ring, or one given back, is refused with `InvalidInput` and
  handed back (`HandBackError`); a claim dropped instead of given back is counted
  (`RingIdentity::lost_slots`), and panics in a debug build. `RingIdentity` mints and reads them
  for a part's own ring. `Statx::rdev`, a device file's numbers. The aliases `RingOf` and
  `PollerOf`.
- `LibcRing` over `io_uring`: one mapping of both queues, the slots mapped and registered as
  fixed buffers, each receive pool a provided-buffer ring, and a sparse fixed-file table with the
  kernel's accept range beside the ring's. An unregister empties the entry at once when no
  operation names it, else marks it closing and cancels what names it, emptying it at the last
  one's end. The drop cancels what is in flight and waits within `drop_within`, then unmaps;
  past the bound it keeps the ring and reports `Leaked::Ring`. In a forked child each call
  answers `Forked` and the drop does nothing. The `Kernel` rows `io_uring_setup`,
  `io_uring_register` (`RingRegister`) and the `unsafe` `io_uring_register_memory`
  (`RingMemory`), with `RingParams`, `SqRingOffsets` and `CqRingOffsets`; the enters use
  `io_uring_enter` outside the trait, each asking `admits_real(RawCall::IoUringEnter)` first.
- The completion driver's operations: `RingOp` (built by `recv`, `recv_multishot`, `send`,
  `accept`, `accept_multishot`, `connect`, `shutdown`, `read`, `write`, `fsync`
  (`SyncKind`), `sync_file_range`, `poll_add`, `poll_multishot`, `timeout`, `cancel`,
  `cancel_fixed_file`, `nop`, and the NVMe passthrough `nvme_read`, `nvme_write`, `nvme_flush`
  and `unsafe nvme_raw` (`NvmeCmd`)), read through `OpKind`. `ring_push`, `ring_push_chain`
  (linked, all or none), `ring_push_or_submit`, `ring_submit` and `ring_enter_by`, which waits
  until a number of completions are posted or a deadline on the world's clock passes; a full
  queue answers `ResourceBusy` and every refusal hands the operation, and its slot, back.
  `ring_next` lends one `Completion` at a time (`Os::Completion<'r>`): its token, result,
  bytes, readiness, NVMe status and result (`NvmeCompletion`), whether more follow, and the
  slot or accepted fixed file it holds, each taken once; its drop returns an untaken slot to a
  pool and unregisters an untaken accepted socket. `nvme_namespace` (an opaque
  `NvmeNamespace`, read from the namespace's character device) and `nvme_identify` (`Cns`,
  `IdentifyPage`).
- `LibcRing` runs every operation of the table: a push checks the operation whole against the books before it
  writes an entry; a timeout is absolute on `CLOCK_MONOTONIC`; a cancel ends the operation in
  flight with that token; an NVMe operation is refused on a ring without `big_entries`, for a
  namespace of another device than its fixed file's, for a format with metadata, or for a
  transfer that is not 1 to 65,536 whole blocks. A message operation's header, address and
  control messages are written into its scratch: `recv_msg` receives into a slot the kernel
  picks and its completion lends `RecvMeta` (`Completion::meta`), read with `Net::recv_msg`'s
  parser; a descriptor a peer attaches is installed close-on-exec and closed when the
  completion is read; `send_to` and `send_msg` build their control messages as `Net::send_msg`
  does, an IPv4 or IPv6 form by the destination, the source, or the socket's family recorded
  at `ring_register` (and inherited by a socket the ring accepts). `ring_next` moves completions the kernel kept
  for want of room into the queue. `LibcCompletion`. The `Kernel` rows `nvme_ns_id` and
  `nvme_identify`, with the promise they answer the device's own facts.
- `LibraryFd`, a library's descriptor borrowed (`unsafe fn borrow_raw`): a descriptor of every
  part and a socket of every network. `AsSocket<P>` and `AsPidfd<P>`, the kinds a call takes.
- `LibcNet` (zero-sized over `Linux` and `SystemClock`, lent from `Host`'s system calls) and its
  handles `LibcTcpStream`, `LibcTcpListener`, `LibcUdpSocket`, `LibcUnixStream`,
  `LibcUnixStreamListener`, `LibcUnixSeqpacket`, `LibcUnixSeqpacketListener`, `LibcReceivedFd`,
  `LibcReceivedSocket` and `LibcPhc`. Every byte call passes `MSG_DONTWAIT`, so a blocking library socket
  never waits; every send passes `MSG_NOSIGNAL`.
- The `Kernel` rows `sendmsg`, `recvmsg`, `sendmmsg`, `recvmmsg` (32 messages a call),
  `recv_errqueue`, and the C library's `getaddrinfo_a` (with no notification), `gai_suspend` and
  `gai_cancel` over `NameLookup`, a lookup's block, freed once glibc's own status says the lookup
  has ended or `gai_cancel` answers that it cancelled it. A lookup abandoned at its deadline is
  freed by a later `resolve_by` or `stats` that finds it ended; `NetStats::resolve_leaks` counts
  those still running. In a child forked from a process that has looked a name up, `resolve_by`
  answers `Forked`. `recvmsg` and `recvmmsg` pass `MSG_CMSG_CLOEXEC`, and close the descriptors
  a peer attached that they do not hand back. `recv_errqueue` answers an ICMP entry's error, a
  pending socket error once the queue is empty, and `InvalidInput` on a socket with no error
  queue. `Net::now` reads the part's clock, which every provided `_by` form checks its deadline
  against on each pass.
- `LibcPoller` over `epoll`, its fork guard taken when made: in a forked child its drop leaves
  the descriptor open. The `Kernel` rows `epoll_create1` and `epoll_ctl` (with `EpollCtl`); the
  waits use `epoll_pwait2` outside the trait, each asking `admits_real(RawCall::EpollWait)` first.
- The `Kernel` rows for the facts: `getifaddrs`, `if_nametoindex`, `rtnl_getlink` (with the
  link's speed from `ETHTOOL_GLINKSETTINGS`), `ethtool_drvinfo`, `ethtool_channels`,
  `ethtool_ringparam`, `ethtool_ts_info`, `rdma_sys_get`, `rdma_dev_get`, `dcb_get`, `phc_open`,
  `phc_gettime`, and the `unsafe` `phc_offset`. The netlink reads open a socket of their own per
  request and parse every reply from bytes.

### Removed

- worldports-host's `Cache` (`Cells`), and `Kept::push`.
- `Worker`, `WorkerExit`, `WorkerOf`, `Os::Worker` and `Os::fork_worker` (`Processes`), and
  worldports-host's `HostWorker`.
- `Timestamp::EPOCH`, `Timestamp::parse_rfc3339`, its `FromStr`, RFC 3339 `Display` and serde
  `Deserialize` (all on `WallTime` now); `ParseTimestampError` (`ParseWallTimeError`).
- `Os::getrandom` (`Random::fill`).
- `Spawn` and `ClockJoin`: a thread starts through `World::threads` (`Threads::spawn`), and is
  joined with `join` or `join_by`.
- `Os::close` (dropping a descriptor closes it), `WaitResult`, `GivenBack`, `ClonedPid`,
  `ClonedExit`, `PollFd` and `PollFlags`.
- `UnixSocket`, `Os::UnixSocket` and `LibcSocket` (`Net`'s socket types).

### Fixed

- A listener or an eventfd the world made stays non-blocking: `Os::fcntl_setfl` refuses to turn
  `NonBlock` off on one, or a duplicate of one, with `InvalidInput`, since an accept and an
  eventfd write pass the kernel no per-call no-wait flag. Before, a program that made one
  blocking saw the plain call wait, and its `_by` form wait for ever. `LibcFd::from` makes an
  adopted descriptor non-blocking. A child's pipe ends read with `preadv2(RWF_NOWAIT)` and write
  with `pwritev2(RWF_NOWAIT)`, so neither waits on a pipe made blocking; `Kernel::pwritev2` takes
  `Option<u64>` (`None` is the file position), as `preadv2` does. The conformance case
  `setfl_keeps_nonblocking` checks the refusal and the accepts' and eventfd write's `_by` forms,
  and the pipe cases run on pipes made blocking.
- `Processes::spawn` reads a child's PID through `PIDFD_GET_INFO`, with no `/proc`; a child
  whose PID cannot be read is killed and reaped, never left as a zombie.
- A poller or `poll` asked only for `WRITABLE` is no longer woken, again and again, by a peer
  that has half-closed: the closed read side is asked only beside `READABLE`.
- A passed descriptor number at or above the soft `RLIMIT_NOFILE` is refused with
  `InvalidInput` before anything is built, and the written-out start closes each run of unused
  numbers with one `close_range`.
- Every signal, glibc's two internal ones included, is blocked around a `CLONE_VM` start; the
  child's stack has a guard page.
- The world's own stdin tells an anonymous pipe from a named FIFO by its file system.
- A name lookup is read only once glibc has dequeued it, which orders its result on a weak
  memory model.
- A wait for a worker whose server has not reaped it ends on a clock that does not move with
  real time.
- `ring_enter_by` waits for the program's own completions: the ring's repeated cancel of a
  closing fixed file no longer ends the wait, and is pushed again only after another completion
  arrives, so a chain waiting on a closing entry no longer spins.
- A refused `subscribe` leaves the signal's action as it was: the handler is installed only
  after the slot and its eventfd are ready.
- `raise`, `kill`, `killpg`, `tgkill` and `pidfd_send_signal` refuse 32 and 33, the C library's
  own signals, with `InvalidInput`, as the actions already did.
- A received slot's length never passes the slot's end, whatever the completion says.
- `ring_register`, `nvme_identify` and `nvme_namespace` send an NVMe `ioctl` only to a character
  device whose major number the kernel lists as NVMe's.
- A passed descriptor number must be below 2^20 as well as below the soft `RLIMIT_NOFILE`, which
  bounds the start's list of closes.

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

[0.2.0]: https://github.com/serle/worldports/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/serle/worldports/releases/tag/v0.1.0
