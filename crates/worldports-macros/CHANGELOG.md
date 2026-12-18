# Changelog

All notable changes to worldports, worldports-host and worldports-macros are recorded here, one entry per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/) with the 0.x rule: a minor version may break.

## [Unreleased]

### Sharing memory with devices and other processes

- Dma-buf fences: `dma_buf_sync_start`/`_end` bracket CPU access, `dma_buf_export_sync_file` and
  `dma_buf_import_sync_file` move a fence in and out as a `SyncFile`, and DRM syncobjs
  (`Syncobj`) wait on and signal timeline points; a sync file set as a timeline point is
  flattened first, as the kernel asks of a fence chain. `dma_buf_info` reads a dma-buf's exporter,
  size and inode, and `descriptor_kind` says what any descriptor is (`DescriptorKind`: a
  dma-buf, a sync file, a memfd with its seals, a device node with its path, or another file
  by the kernel's name for it).
- `Booked`, the contract a part implements so a posting seam can hand a range to the kernel and
  know when it is back; `XdpBuffer`, `DevmemBuffer`, `ZcrxBuffer`, `ZeroCopyBuffer` and
  `DirectBuffer` are the kernel families' posting seams over it.
- `Advice::WipeOnFork` and `KeepOnFork`; `process_identity`, `self_identity` and
  `peer_pidfd` name a process by its pidfs inode, which no other process gets.
- `recv_fds` refuses a message cut in its bytes as well as in its descriptors
  (`FdsTruncated::bytes_cut`).
- The ring reads and writes the caller's own registered ranges: `ring_register_buffer`
  (unsafe) and `ring_unregister_buffer`, `BufferIndex::slice` to a `FixedSlice`, and the
  unsafe `RingOp::read_fixed`/`write_fixed`, whose promise covers the bytes from the push to the
  reap, with `DioAlign` for direct I/O. A give-back is refused
  while a fixed operation names the range; the pages stay pinned until the kernel's tag
  completion, which no `ring_next` hands out, and `ring_buffer_released` and
  `ring_released_buffers` read the `BufferRelease` the give-back answered. A read-only mapping,
  a range past 1 GiB and one past `RLIMIT_MEMLOCK` are typed refusals.
- `kcmp_file_number` compares a held descriptor with a number given up to a library, and
  `adopt_fd_number` (unsafe) takes the number back.
- `udmabuf_create_list` makes one dma-buf of several memfd ranges, refused first with a typed
  `UdmabufRefusal` (seals, pages, the module's limits from `udmabuf_limits`).
- VFIO and IOMMUFD maps for a device's reach (all unsafe): `vfio_map_dma` and `vfio_unmap_dma`
  on a type 1 container (`VfioDmaFlags`), `iommufd_map_file` of a memfd or a VFIO dma-buf, and
  `vfio_device_dma_buf`, a VFIO device's region exported as a `DmaBuf`.
- The typed requests of a device handed to user space (all unsafe). VFIO: `iommufd_ioas_alloc`,
  `vfio_bind_iommufd`, `vfio_attach_iommufd`, `vfio_device_info`, `vfio_region_info` (with the
  parts of the region that can be mapped), `vfio_irq_info`, `vfio_set_irqs` with eventfds,
  `vfio_unmask_irqs` and `vfio_device_reset`. DFL FPGAs: `dfl_port_info`,
  `dfl_port_region_info`, `dfl_port_reset`, `dfl_port_set_irqs` and `dfl_fme_port_pr`.
- Device registers: `Register<u32>` and `Register<u64>` name an aligned word of a mapping (made
  once, unsafe), `mmio_read32`, `mmio_read64`, `mmio_write32` and `mmio_write64` access it whole,
  one volatile access a call, and `Watched::Register32`/`Register64` let a spin watch one.
  Conformance case `register_access`.
- `ScheduledOs<C>`, the stand-in `Os` of a simulated world whose threads take turns: its futex
  waits and its spins block in the thread's `Scheduler`, and the rest answers as `NoOs` does.
- `procmap_query` answers the area an address lies in (`Vma`: its range, access, page
  size, file offset and inode) with one look-up, for a mapping the program
  did not make. Conformance case `vma_at_an_address`.
- A single-issuer ring and what it lends stay on the thread that made it, checked by the
  compiler. `LocalOnly`, a zero-sized field, is what does it, for a program's own thread-owned
  types too. `Slot`, `FixedFile`, `RingOp`, `OpKind` and `Completion` gain the ring's issuer as a
  type parameter, `AnyThread` by default; `Os::Completion<'r>` becomes
  `Os::Completion<'r, I>`, and `Os::Ring` is `Send + Sync` for the other issuers only
  (`World::Os` asks it). A program waits for such a ring through a poller.
- `Lend`, a source whose items borrow it: `take` lends the next, a ring's completion say.
- `Os::report_leak` reports a resource the world did not make and its owner could not release: it
  never fails, so a drop may call it, and a test world keeps the report. `Host` tells its kernel
  (`Leaked::Reported`). Conformance case `leak_reported`.
- What an event loop asks of the waits: `RingOp::futex_wait` and `futex_wake` wait on a word
  through a ring; `net.resolve_start` starts a name lookup that `net.resolve` asks for its answer
  (`Net` gains the associated type `Lookup`, which every implementor names: `Never` where it
  resolves nothing); `syncobj_eventfd` makes a syncobj point a descriptor to poll; `ring_close` and
  `ring_close_by` close a ring without its drop waiting, and hand it back while an operation is in
  flight. Conformance cases `ring_futex`, `ring_closes` and `ring_readable` (a single-issuer
  ring's descriptor reports a completion the kernel has deferred).
- Descriptors on a byte stream: `unix_stream_send_fds` and `unix_stream_recv_fds`, with `_by`
  forms, send and receive bytes of a Unix stream with descriptors attached, as Wayland does. A
  receive puts them in the spare capacity of the caller's `Vec` and allocates nothing
  (`Kernel::recv_fds_into`); more than it has room for is `FdsTruncated`. Conformance cases
  `stream_fds_reads`, `stream_fds_edges` and `stream_fds_nothing_yet`.
- `Net::peer_credentials` gives the process and the user at the other end of a connected Unix
  socket (`PeerCredentials`), as the kernel recorded them at the connection, and `ENODATA` for a
  socket with no peer recorded. Conformance cases `peer_credentials` and, with a `Forker`,
  `peer_credentials_after_exit`.
- `Clock::at_monotonic` gives the `Timestamp` of a reading of the kernel's `CLOCK_MONOTONIC`, such
  as a compositor's presentation time: `None` from a clock that does not follow it, the provided
  answer, and from `SystemClock` for a reading older than its zero.
- `dup_cloexec_from` duplicates a descriptor to a number at or above a floor and hands it out
  as an `OwnedFd`, for a library that may close what it is given.
- `AF_XDP` over a memory layer's parts: `XdpBuffer` answers a part's chunk (`xdp_addr`,
  `xdp_tag`), the unsafe `Frame::from_booked` mints its frame, and the poster finds the part
  again from the address of the frame the kernel hands back. The layer takes its chunks out of
  the UMEM's account first (`take_unissued`), so `issue` never mints them; `from_booked` panics
  for a chunk never taken (`XdpUmem::taken`). `xdp_umem_over_raw`'s promise
  allows a part's holder to reach its chunk while no frame of it exists.
- `netdev_queue_get` and `netdev_queues` read what is bound to a network device's queues
  (`QueueBindings`: an `AF_XDP` socket, a devmem binding, an `io_uring` zero-copy area) over the
  netdev generic-netlink family, without privilege: the word a drain waits on for a binding's end.
- `RingId` names a ring: `RingIdentity::id()`, and `ring()` on each claim (`BufferIndex`,
  `FixedSlice`, `BufferRelease`, `Slot`, `FixedFile`, `Group`), so a layer above can tell which
  ring a registered buffer belongs to.
- devmem TCP: `devmem_bind_rx` (unsafe: the card writes the dma-buf's memory) and
  `devmem_bind_tx` bind a dma-buf to an interface (`DevmemBinding`, held by its netlink
  socket), `recv_devmem` answers a receive's pieces in order (`DevmemFragment`: copied, or left
  in the dma-buf with its token), and `devmem_dontneed` (unsafe: a give-back ends the right to
  the bytes) gives tokens back (`DevmemTokens`). A card that cannot is refused with the kernel's error:
  `Unsupported` for a driver without queue restarts, `InvalidInput` with header split off.
- The ring is generic over its issuer: `Os::Ring<I: RingIssuer>`, named `RingOf<W>` for a ring
  any thread enters and `RingOf<W, SingleIssuer>` for one made by `ring_setup_single_issuer`
  (`SINGLE_ISSUER`, `DEFER_TASKRUN`, 32-byte completions), which refuses a call from any thread
  but its maker with `OtherIssuer`. An `Os` implementation writes `type Ring<I: RingIssuer>` and
  adds `<I: RingIssuer>` to each ring method. The maker check reads a thread-local copy of the thread's id, so
  a single-issuer push costs what a shared ring's does (20.5 ns here).
- A ring's submission thread: `RingConfig::sq_poll` (`SqPoll { idle, cpu }`, `IORING_SETUP_SQPOLL`)
  has a kernel thread take each entry as it is pushed, so a submit makes no system call while the
  thread is awake and wakes it with one when it sleeps. The kernel refuses it on a single-issuer
  ring (`InvalidInput`). `RingConfig` has a new field: a literal without `..` must name it.
- `ring_setup_polled` makes a ring whose completions are polled from the device
  (`IORING_SETUP_IOPOLL`), `RingOf<W, Polled>`. It takes reads and writes on drives that have
  poll queues; a drive without them is refused at `ring_register`, and an operation no device
  polls for at the push, each with a `PolledRefusal` inside an `Unsupported` error. Conformance
  cases `ring_sq_poll` and `ring_polled`.
- Netlink refusals carry the kernel's words: each netlink socket asks for extended
  acknowledgements, and an error with a message is a `NetlinkRefusal { errno, message }` inside
  the `io::Error`; `errno_of` reads the code of any error, wrapped or not, and a told call's end
  carries it. An interface or devlink name the kernel could not take (empty, too long, with a
  NUL) is refused `ENODEV` before any request.
- `Net::send_devmem` (unsafe): a devmem send of a range of the dma-buf a send binding holds,
  the card reading the bytes itself (`MSG_ZEROCOPY` with `SCM_DEVMEM_DMABUF`); each send is
  reported done on the error queue. On a socket without `SockOpt::ZeroCopy` the kernel refuses
  it with `EINVAL`. Its promise: the socket's route keeps scatter-gather (no TCP-MD5 or TCP-AO
  key, no `IPsec` without offload, the card's `sg` on), without which the kernel reads the range
  as the program's own addresses.
- `io_uring` zero-copy receive, on a single-issuer ring only: `ring_zcrx_register` (host
  memory) and `ring_zcrx_register_dma_buf` register an interface queue with its area (both
  unsafe: the card writes the area), `RingOp::recv_zc` receives from it, and each completion
  lends a `ZcrxBuf` (`Completion::take_zcrx`), read with `ring_zcrx_bytes` and given back with
  `ring_zcrx_refill`. A buffer is minted only by its ring's receive and refused by any other
  ring. The area stays mapped, and is never remapped, until the ring is dropped; the card may
  write it until the kernel restarts the queue after the drop, which `netdev_queue_get` shows; a single-issuer ring dropped off its thread with a receive in
  flight is kept for good.
- `memory_pins` answers the process's pinned and locked bytes and its `RLIMIT_MEMLOCK` (`Pins`).
- Zero-copy sends: `SockOpt::ZeroCopy`, `SendFlags::ZEROCOPY` in the new `SendMeta::flags`, and
  `recv_errqueue` answering a `TxReport`, `Stamp` or `ZeroCopyDone { sends, copied }`, whose
  `ZeroCopySends` covers a run of send numbers across their wrap. This changes
  `recv_errqueue`'s answer from `TxStamp`.
- Conformance cases for each: `dma_buf_fences`, `syncobj_timeline`, `ring_fixed_buffers`,
  `descriptor_given_up`, `memory_pins_count_locks`, `zero_copy_send`, `devmem_refusals`, among
  others.

### What a card offers

- `Net::xdp_features` reads an interface's XDP actions, `AF_XDP` zero-copy segments and the
  receive and transmit metadata it serves (`XdpCaps`, with the flag sets `XdpFeatures`,
  `XdpRxMetadata`, `XskFeatures`).
- `Net::ethtool_rings` reads ring sizes and the receive settings zero-copy depends on: header
  split (`TcpDataSplit`) and its threshold (`EthtoolRings`). `Net::ethtool_features` lists each
  offload feature by the kernel's name, offered, wanted, on and fixed (`EthtoolFeature`).
- `Net::devlink_ports` lists every devlink port with its instance, flavour, interface and
  controller (`DevlinkPort`, `DevlinkHandle`, `PortFlavour`); `Net::devlink_eswitch_mode` reads
  an instance's e-switch mode (`EswitchMode`, `CAP_NET_ADMIN`); `Net::devlink_info` reads its
  driver, serials and firmware versions (`DevlinkInfo`, `DevlinkVersion`), the E810's DDP package
  among them (`fw.app`). Case `capabilities_read`. A part that does not serve them answers
  `Unsupported`, as before.

### A pidfd told without `/proc`

- Below a device floor without pidfs, `Fs::statx` tells a pidfd from any other descriptor by
  `pidfd_send_signal` with signal 0 (`EBADF` for anything else), no longer by reading
  `/proc/self/fd`. The `fs.statx` row lists `pidfd_send_signal` in place of the std file read.

### AF_XDP sockets

- `Net` has `AF_XDP`: `xdp_umem` maps and registers a UMEM, `xdp_bind` binds a socket to one
  queue of an interface with its four rings mapped and answers its two halves (`XdpRx`, `XdpTx`),
  `xdp_kick_tx` and `xdp_kick_rx` make the kernel look at a ring, and `xdp_statistics` and
  `xdp_options` read a socket's drops and whether zero-copy was granted. A part that does not
  serve it names `Never` for the three new associated types (`XdpUmem`, `XdpRx`, `XdpTx`): an
  implementation of `Net` written before them adds those three lines. The three traits are `unsafe`
  to implement: a frame's bytes are read through the UMEM, so an implementation promises its
  account (a chunk handed out once, the bytes its frames name, a constant power-of-two chunk
  size, the halves' tag and chunk size those of their UMEM). A UMEM's tag is an `XdpTag`, which
  only `XdpTag::next` makes, from one counter for the process, so a simulated UMEM and the host's
  never share one.
- The data path is no call: `rx.fill`, `rx.receive`, `tx.transmit` and `tx.complete` move a burst
  through the mapped rings and tell no world. A `Frame` is the move-only token of one chunk, the
  one way to its bytes; `Frames`, `Received` and `Outgoing` are the fixed containers tokens
  travel in. `fill_addrs`, `transmit_descs`, `receive_descs` and `complete_addrs` are the bursts
  over raw addresses, for a program that keeps its own table.
- `Kernel` has `xdp_socket`, `xdp_umem_reg`, `xdp_ring_size` and `xdp_bind`, and a promise about
  the rings (*XDP rings*). worldports loads no XDP program: a BPF library steers a queue to the
  socket, whose descriptor either half is.
- Conformance: `xdp_umem_issues_once` and `xdp_reads_need_xdp_socket` run on any world, and
  `link_cases` lists five cases that move frames over a link the caller gives in
  `Served::xdp_link` (`NotRun::NoXdpLink` without one). `Served` has that new field.
- The guide's chapter 19 teaches the UMEM, the chunks and the four rings, with a worked example.
- On a real card (an Intel E810, zero-copy): `tx.needs_kick()` is always true without
  need-wakeup, in zero-copy as in copy mode, where it answered false and a frame waited for the
  driver's next interrupt; a socket bound to a queue whose last zero-copy socket left frames in
  flight no longer takes the completions the driver counts for them as chunks of its own;
  `XdpStatistics` says what an empty fill ring counts in each mode, and the `xdp_drop_counted`
  case takes either count.
- The test crate has `the_xdp_cases_pass_over_a_cabled_pair`: the cases that need two cabled
  ports, told the ports in the environment (chapter 19, *The cases on a real card*).
- `Net::xdp_umem_over(map, offset, &cfg)` registers a UMEM over a mapping the caller made (huge
  pages, a hugetlbfs file): the UMEM takes the mapping and keeps it mapped, and a refusal hands
  it back. `unsafe fn xdp_umem_over_raw(memory, &cfg)` is the same over memory worldports did
  not map, which the caller keeps mapped. Both have default bodies, so an implementation of
  `Net` outside the workspace is not broken. Conformance: `xdp_umem_over_takes_the_mapping`.
- `Mapped`, an `unsafe` marker of a mapping whose run stays mapped where it is while the value
  lives. `Os::Mapping` is bounded on it (a part outside this repository adds one
  `unsafe impl Mapped` for its mapping type), and `Net::xdp_umem_over` takes any `Mapped`
  value: the part's own mapping, or a share of a block the caller keeps, so one block can be
  registered with several devices at once. The call's contract now says what holds then: no
  Rust reference reaches the range except through frames; another device may hold a
  registration of the same pages.
- A port that is up and has lost its carrier is not seen by an `AF_XDP` socket's kicks on an
  E810; only the socket's own port set down is (`ENETDOWN`). The guide says so.

### A descriptor crossing to a library and back

- `LendFd`: a resource lends the real descriptor behind it to a call that borrows the number
  (`fd.lend_fd()?`). `Host`'s descriptors and files always lend; a simulated world answers
  `Unsupported` for a resource with no real descriptor.
- `IntoOwnedFd` and `IntoOwnedFdError` move from `worldports-host` to `worldports`, unchanged:
  the contract now has the word for giving a descriptor away. Import them from `worldports`.
- `Os::adopt_fd(owned)`: a descriptor made outside the world becomes one of its resources, or
  is handed back (`HandBackError<OwnedFd>`). It is a call an observer sees and can refuse. On
  `Host` it replaces `LibcFd::from(OwnedFd)`, which is removed: the adoption is the same
  (non-blocking, marked by kind) and now goes through the world's kernel.
- `ShareFds`: the one bound for a world whose descriptors and files are lent and given away,
  held by every world that has the four.
- `conformance::descriptor_crossing` checks the three on a world with the bound.

### A bit mask on futex wait and wake

- `Os::futex_wait_bitset_by(word, expected, mask, deadline)` and
  `Os::futex_wake_bitset(word, n, mask)`: `FUTEX_WAIT_BITSET` and `FUTEX_WAKE_BITSET`, the same
  system call as the plain pair. A wake reaches only waiters whose mask shares a bit with its
  own; a plain wake reaches every waiter, and a plain waiter answers every mask. The mask is a
  `NonZeroU32`. Both are provided methods answering `Unsupported`, so `futex_wait_by` and
  `futex_wake` keep their signatures and no implementation of `Os` changes; `Host` serves them,
  and the wait follows the world's clock as `futex_wait_by` does.
- Conformance: `futex_bitset`, a listed case: a matching mask wakes the waiter, another never
  does.

### Host memory as a dma-buf

- `Os::udmabuf_create(&memfd, range)` makes a dma-buf of a memfd's pages through
  `/dev/udmabuf`, close-on-exec, and answers it as `DmaBuf<Self::Fd>`: the world's descriptor
  with its size, the one type a device library's import call takes. `DmaBuf` lends its number
  and is given away as the world's descriptor is; `DmaBuf::from_exported` names a dma-buf a
  device library exported and the world adopted. A part that does not serve the call refuses
  with `Unsupported`, the default.
- `Kernel::udmabuf_create`, the `ioctl`, with the raw call `UdmabufCreate`.
- The catalogue lists what the call was measured to answer unprivileged: `EINVAL` for a memfd
  without the `SHRINK` seal or with a write seal, a range not of whole pages, empty, past the
  file's end or past the `udmabuf` module's size limit (64 MiB by default), `EBADFD` for a
  secret memfd, `ENOMEM` for an empty hugetlb pool, `EACCES` and `ENOENT` for the device node.
- Conformance: `udmabuf_over_memfd`, a listed case, reads the module's limit through the
  world's files and checks a dma-buf one page past it is refused.

### A spinning poll

- `World::spin_poll_by(deadline, poll)` polls a condition only a call can read until it answers
  or the deadline passes on the world's clock, with the idle and spin hints between polls. It is
  a provided method, so no world outside the workspace is broken. Conformance:
  `spin_poll_by_polls_to_its_deadline`.

### A library's own calls, made as world calls

- `w.call::<post_send>(qp).run(|| ..)` makes a call that a library declares (`LibraryCall`) with the
  same enter, leave and sites as the world's own. A test can count it, refuse it with the library's
  own failure, or have it made and then reported as failed; on `Host` it compiles to the bare call.
  `run_always` is for a call that must happen, such as one in a drop.
- `post_send::failure(&answer)` reads an answer with the convention the entry declares (`ByCode`,
  `NegatedErrno`, `NullErrno`, `MinusOneErrno`, or a library's own `Convention`).
- `library_calls!` checks a library's entries where they are declared, and links them into test
  builds. Its file is a literal, or a constant in parentheses (`(Ibverbs::SONAME): [post_send]`).
  `sites!` takes a library's call by its alias: `quotes.publish: rdma.post_send`.

- In `sites!`, `super.post_send` names the module the table is written in, as `self.` and
  `crate.` did; and the message for a label that is no call shows a library's form,
  `<alias>.<call>`.

### Watching a world in a test

- `observed! { observer: o }` tells one `Observer`, a safe trait, the system calls, clock calls,
  library calls, sites and points of a world. It needs `worldports-host`'s feature `test_util`.

- Every call of the files part tells its kernel, and so an observer: the whole-file and path calls
  (`fs.read`, `fs.open`, ..), the locks, the extended attributes and `open_by_handle_at` can now be
  counted, and refused with any error its row lists, as the storage calls could. A call on a descriptor of another
  part that the files part cannot read (`EBADF`) is told too.
- A wait on a descriptor or a ring (`os.poll`, `os.poll_by`, `os.poller_wait`, `os.poller_wait_by`,
  `os.ring_submit`, `os.ring_enter_by`, `net.poll`, `net.poll_by`) tells its kernel once, however
  many times it looks.
- A call made of others tells its kernel once, as itself: `net.recv_by` and the network's other `_by`
  forms, `os.ring_push_or_submit`, `random.next_u64` and `random.stream`. Before, its parts were told
  (`net.recv`, once per look; `random.fill`), so a test that refused `net.recv` to fault a `recv_by`
  now names `net.recv_by`.
- The errors a test may refuse a call with are those the manual pages of its system calls list
  (`ENAMETOOLONG` and `EXDEV` for a path call, `ESRCH` for `os.pidfd_open`, `ENOTCONN` for
  `net.shutdown`), without those its arguments cannot cause. A call that makes no system call (the
  ring's bookkeeping) lists none, and so cannot be refused. The device calls and the network's
  netlink, ethtool and clock calls have no page, and keep the errors of their kind.
  `CallFacts::system(entry)` answers each list. `fs.flock` and `fs.ofd_lock` are places a simulator
  may switch threads, and `shm.unlink` no longer reads as moving ownership.
- Every call of the environment and of the loader tells its kernel, and so an observer. A test can
  count each, refuse `env.current_dir` with an error of `getcwd(3)`, and refuse `loader.open` with
  `ENOENT` (it answers `LoadFailure::Absent`), `EACCES` or `ENOMEM` (`LoadFailure::NotLoaded`). The
  lookups and the variables have no failure, and cannot be refused.
- Every other call tells its kernel too, for counting: the waits on a word (`os.futex_wait_by`, the
  spins), `os.futex_wake`, `os.page_size`, `os.cpu_features`, `net.stats`, `processes.pid`, and the
  threads' `park_by`, `unpark`, `lock`, `lock_by`, the condition variable's calls and
  `barrier_wait_by`. None lists a failure, `processes.pid` included, so none can be refused. A lock or a
  park that waits is one call, however many times it sleeps.
- A resource's drop tells its kernel, under its type's name (`LibcMapping::drop`, `LibcFd::drop`,
  `PosixRegion::drop`, `LibcJoinHandle::drop`, `LibcRing::drop`, `LibcChild::drop`), as a call that
  must run: it cannot be refused. A drop inside a call is told inside it.
- A system call that unwinds is left, as a library call is: when its body panics, or a closure of
  the program's that runs inside it does (a spin's predicate), the kernel is told through the new
  `Kernel::leave_unwound`, and an observer through `leave` with `Ended::Panicked`. A kernel that
  wraps another forwards it; `conformance::forwards` checks that. Before, such a call was entered
  and never left; so was a call that cannot fail when it stopped the program because its
  kernel does not admit the real call it makes.
- An observer that panics in a hook called on an unwinding thread (`leave` with
  `Ended::Panicked`, or a hook of a drop the unwinding runs) no longer ends the process. The
  observed world catches the panic and raises it at its next call on a thread that is not
  unwinding, or when it is dropped; the test sees the first panic until then.
- A drop whose kernel panics in `enter` (an observer that refuses it is reported that way) still
  releases through its kernel and is left; before, the descriptor was closed behind the kernel.
- In a forked child an observer is told nothing: the child's calls are made, and told to nobody.
- Every handle whose drop tells its kernel remembers the process that made it, and its drop in
  any other process (a forked child) tells no kernel, an observer's or not: no `enter`, no
  `leave`, no `leak`. A descriptor, a mapping, a shared region, a poller and a thread's handle
  release the child's copy straight through the system; a ring and a child are left as they
  are. A handle the child makes itself tells its kernel as before. A poller dropped in a forked
  child now closes the child's copy of its descriptor, where it kept it open and told
  `Kernel::leak`. On `Host`, `LibcFd` and `LibcPoller` grow by 4 bytes and `LibcMapping` by 8,
  and making or dropping one reads the fork guard's word.
- `net.received_socket` is left with the error it answers when the descriptor is not a socket.
- `conformance::told_once` checks that a world tells each labelled call once, as itself.

- `parts! { fs: NoFs }` and `parts! { os: NoOs, threads: NoThreads }` compile: `Host`'s
  resources, and std's, are descriptors of both stand-ins, as they were of the other eight.
  `NoOs` answers a wait at once, so it composes only with `NoThreads`.

### A sandbox

- `Sandbox::denying(&["fs", "os.munmap"])` is a kernel that makes every call for real except the
  ones it denies, where it panics, naming the call, its arguments and the program's line. It denies
  a part, one call, a library or one of its calls; a release (a drop, a `run_always`) and a call on
  a thread that is already unwinding are let through.
- A name the sandbox does not know is refused when it is made, with the names it accepts: a part
  that has calls, one of its calls, a library (the word before the dot in the entries of its
  `library_calls!` table) or one of its calls. A library is known by its table: those linked into
  the binary with `site_tables`, and those given to the new `Sandbox::denying_with`.
  `CallFacts::system_entries` lists the contract's own entries.

### Libraries that only load together

- `Loader::open_set(members, flags)` loads a list of libraries as one set: each resolves its
  names against all of them, and with `LoadFlags::standard()` nothing outside the set sees any of
  them. It is for a vendor's files that use each other's symbols and record none of it (SPDK's are
  an example), where `open` of any one fails with an undefined symbol and no order of single
  opens exists. A member already loaded joins as the object it is, two sets may share a member,
  and each member is then found with `in_process`. The method is `unsafe`, as `open` is, and has
  a default that answers `LoadFailure::NotLoaded`, so a world that opens no set needs no change.
- A set that fails loads nothing. `LoadFailure::Absent` names the member found nowhere, so a
  caller that can do without it opens the set again without it; any other failure is
  `NotLoaded` of the set's first member, with the linker's text.
- `Host` opens a set through a list object: a shared object with no code that needs each member,
  written to a sealed memory file and opened by its path under `/proc/self/fd`. It needs
  `memfd_create` and `/proc`, and says which is missing; it keeps one descriptor per distinct
  list for the rest of the process, of which its kernel is told (`Kernel::leak`, as
  `Leaked::Fd`).
- A set is one call, `loader.open_set`, told once with its members: an observer or a sandbox
  sees them, and can refuse or deny the set. `sites!` labels it (`quotes.storage:
  loader.open_set`), and `RAW_CALLS` lists the kernel methods its memory file is made with.
- `conformance::loader_set_missing_member` checks what any world answers for a set it cannot
  open, and `conformance::loader_set_coherence` checks an open set against `Loader`'s new
  coherence rule 9: every member is in the process and in the link map.

### More cases for a simulator

- Ten simulator-only cases join the eight: `threads_sim_cycle_backoff`,
  `threads_sim_lost_wake_timeout`, `threads_sim_spin_fair`, `threads_sim_blocked_outside`,
  `threads_sim_event`, `threads_sim_handshake`, `threads_sim_tas_spinner`,
  `threads_sim_second_look`, `threads_sim_livelock` and `threads_sim_fork_refused`. They check a
  cycle of timed waits, a lost wake, spinners, a late arrival, a lock handed to a thread that polls
  for it, a livelock's report and a fork around the world.

### Conformance: a call the world does not serve

- `Breach::is_unserved()` says whether a breach is a world not serving what the case needs: a
  `Breach::Setup` whose call answered `Unsupported`. A world that serves a subset of the
  contract expects it of the cases outside its subset, and reads any other breach as a rule it
  broke.

### The busy-poll budget

- `SockOpt::BusyPollBudget(u16)` is `SO_BUSY_POLL_BUDGET`, beside `BusyPoll` and
  `PreferBusyPoll`, whose docs now say what each needs: any process sets the poll time, turns
  the preference off and sets a budget of 0; turning the preference on and raising the budget
  need `CAP_NET_ADMIN`. The conformance case `busy_poll_options` checks that on a UDP socket.

### The parts' methods, as data

- `Part` names the eleven parts of a world, and `Part::methods()` lists every method of a
  part's trait as a `PartMethod`: its name, its entry name (`fs.rename_at`), and its
  `MethodBody`, which is what the trait gives the method when a world leaves it out: `Required`,
  `Unsupported` (the default that refuses) or `Provided`. `PartMethod::facts()` is the
  catalogue's row for the call, where it has one. `Part::named`, `Part::of_entry`,
  `Part::method` and `PartMethod::of_entry` look a name up. The table is `const`, allocates
  nothing, and is there without the `std` feature (`facts()` needs it).
- The rows are generated from the traits' source by `cargo xtask part-table`, and three checks
  fail when a trait and its rows differ. A simulator's lint reads the table for the release it
  builds on, where before it had to read the traits' source files, most of `Os` being written
  through macros.
- `Resource` and `ResourceMethod` list, in the same way, every method that is no part's: those
  of `World` itself (`Resource::WORLD`) and of the traits of what a part hands out or every
  resource has (`MAPPING`, `REGION`, `FORK_GUARD`, `COMPLETION`, the three atomics, `LEAK`,
  `DESCRIPTOR`, `DESCRIPTORS`, `SCHEDULER`, `ENDPOINT`, `STORE`), with the part that hands each
  out (`Resource::part`). A method's name there is `<resource>.<method>` (`mapping.zero`), a
  name for tools only. A check reads the public API and fails on a public trait that is no
  part's, no resource's and has no stated reason to have no rows.
- `PartMethod::takes_deadline()` and `ResourceMethod::takes_deadline()` say whether a method
  takes a deadline, read from its signature. Today these are the methods named `…_by`,
  `clock.sleep_by_async` and `scheduler.block`, which a test states.

### Cached cells wake only when a thread waits

- A cell's slot keeps a count of the threads that may be asleep on its state word. The end of
  an `init`, the guard of a panicking `init` and an `install` read it after they move the word,
  and call the world's `os.futex_wake` only when it is not zero. Before, each made the wake
  every time, so a world was told one `os.futex_wake` for every cell initialised, waited for
  or not. A `cached_by` that finds the cell being made counts itself, reads the word again,
  then sleeps; a `cached`, which never waits, is never counted.
- What a kernel, an observer or a simulator sees: no `os.futex_wake` for a cell no thread
  waited for; one for a move of the word that a `cached_by` was asleep on, or about to be. A
  forked child inherits the count as it stood, so its first move of such a cell's word may
  make a wake nobody needs.
- The ordering is model-checked (the count read after the word moves, the waiter's add before
  its read of the word), with loom models of the counted waiter, the install's wake and the
  quiet end, and Miri over the racing unit tests.

### Waits on a clock that is not real time

- Fixed: on a world whose clock does not move with real time (`parts! { clock: ManualClock }`),
  `Host`'s system-call, network, process and signal waits answered "nothing yet" when the real
  time the deadline had left was up, though the world's clock had not reached the deadline. The
  contract's rule is that a `_by` call answers "nothing yet" no sooner than its deadline on the
  world's clock, which the threads part already kept. Now every wait reads the clock again when
  the kernel's timeout ends, and waits again for the time then left unless the deadline has
  passed: `os.futex_wait_by`, `os.poll_by`, `os.poller_wait_by`, `os.eventfd_read_by` and
  `_write_by`, `os.ring_enter_by`, `os.waitpid_wall_by`, every `_by` call of `Net`,
  `processes.wait_by`, `read_by` and `write_by`, `signals.recv_by`, and the pidfd wait of
  `threads.join_by`.
- **What changes for a test.** A wait with a deadline ahead on a `ManualClock` that nothing moves
  no longer times out by itself: it is held until its event comes or the clock is advanced past
  the deadline from another thread. An advance is seen when the wait's current sleep ends (at
  most the time that was left on the clock), not at once. On `Host` and any world on the
  system clock nothing changes: the first timeout is the deadline.
- `processes.wait_by` no longer counts real time against a worker whose server has not reaped
  it: its deadline too is the world's clock alone.
- The conformance cases that wait are run on a manual clock moved at half the pace of real time,
  and the whole list on one moved at real pace; `loopback_stream` is listed as a case that
  waits (it waits out a send on a full stream).

### Conformance: the list of the cases, and what a world declares

- `conformance::cases::<W>()` lists every case that takes only the world,
  `conformance::fork_cases::<W>()` the five that fork, and `conformance::probe_cases::<W>()`
  the two that look at something the caller makes. Each is a `ListedCase`: its `name()`, the
  calls it `requires()` by entry name (the calls that can fail and whose answers it reads), the
  parts of those calls (`needs()`), whether it `waits()` on the world's clock, whether it
  `forks()`, `needs_own_process()` or `takes_probe()`, and `run(w)` / `run_forked(w, forker)`.
  `ListedCase::named` finds one.
- `ListedCase::exercises()` is every call the case makes, measured: the calls it requires, and
  with them the ones that cannot fail and the ones whose answers it does not read.
  `ListedCase::exercising(method)` goes the other way, from a `PartMethod` to the cases that
  make it, so a world's lint can credit a call it serves to a case of the suite. 144 of the 312
  methods are made by some case; the repository's tests name the other 168, each with its reason.
- The three checks with errors of their own are listed too. `fds_truncation` is a case of
  `cases()`. `loader_coherence` and `loader_set_coherence` are the `probe_cases()`: `Served` has
  a `loader_probe` and a `loader_set` for them, and without one the case is reported as
  `NotRun(NoLoaderProbe)` or `NotRun(NoLoaderSet)`. A coherence rule broken is
  `Breach::Incoherent`, which carries the `Incoherence`.
- `Served` is what a world declares: the parts it serves, the calls of them it leaves out,
  whether its clock moves, whether the caller has the process to itself, and a forker.
  `Served::check(&w)` runs the whole list and returns a `Report` of each case's `Outcome`:
  `Passed`, `Unserved` (as declared), `NotRun` (with a `NotRun` reason), or one of three
  failures: `Breached`, `LeftOut` (declared served, answered as unserved) and `ServedAfterAll`
  (declared unserved, passed). A world that serves a subset no longer lists its cases by hand,
  and a case added in a later release is run or reported with no change to the caller.
- Every case function is unchanged and still callable by name. The simulator-only cases, the
  library-call cases and the cases on two worlds are not listed.
- The repository's tests check that the list is every case once, that it is the cases with a
  test of their own, that the calls each case `requires()` are exactly the calls it fails
  without, and that the calls it `exercises()` are exactly the calls a run of it made.

### The linked tables, read past a clash

- `Sites::tables()` and `LibraryCalls::tables()` return every table linked into the binary
  without checking them, and never panic. `Sites::linked()` and `LibraryCalls::linked()` are
  those tables, checked: they panic for every caller when two modules declare one name, which in
  a test binary that links two such fixtures fails every test that reads a site. A simulator
  that would refuse only the test naming the clashing site reads `tables()` and checks with
  `Sites::check` or `LibraryCalls::check`.

### Documentation corrected

- The guide said the timing cases hold under a `ManualClock`. They need the world's clock to
  move while the case's thread waits: on a clock moved by hand, another thread must advance it,
  and with nothing moving it a timing case never returns (chapter 17, section 3c).
- A `TypedCall`'s written arguments are stated to be text for a person: they may name numbers
  of one run (a descriptor, an address, a process's id), and their form may change in any
  release.

### Fixed

- A conformance case no longer reports a call the world does not serve as a wrong answer. Every
  answer a case reads is looked at for `Unsupported` first, and answers `Breach::Setup`, as
  the guide says: before, a case whose first call to a part was the call it checked
  (`rename_noreplace`, `process_identity`, `command_path`, `missing_program`,
  `refused_signals`), and any case on a part that left one of its calls to the default,
  answered `Breach::Answer`. This held for 76 calls across 49 cases.
- A ring case on a world that refuses to take a claim back (`os.ring_unregister`,
  `os.ring_give_back`) answers its breach; in a debug build it panicked on the dropped claim.
- `conformance::fds_truncation` answers `CutIncoherence::Setup` for a world that does not serve
  `net.recv_fds_by`, not `NotOwn`.
- `processes.spawn` no longer fails with `ESRCH` when `SIGCHLD` is ignored and the child ends
  before its PID is read: while the kernel reaps the process's children itself, the child is
  started with the written-out `clone`, which answers the PID. `Kernel::pidfd_spawn` answers
  that PID beside the pidfd (`None` from `pidfd_spawn(3)`).
- `os.nvme_identify` and `os.nvme_namespace` tell their kernel that they ended when their
  descriptor is of another part; they were entered and never left.
- `conformance::processes_nothing_yet_is_none` leaves no process behind: its child was a shell
  whose own child outlived the kill.

### Breaking

- `Net::ethtool_ringparam` is `Net::ethtool_ring_sizes`, and its `EthtoolRingParam` is
  `EthtoolRingSizes`: the sizes are all it reads, where `Net::ethtool_rings` reads header split and
  its threshold too. The `Kernel` method and the `RawCall` are renamed with it.
- `RAW_CALLS` has a row for every call of the files part, with `RawCall::StdFile` where no `Kernel`
  method makes it; `processes.spawn`'s row names it too. The waits on descriptors and rings have
  rows, and every row names the waits its call may make (`Ppoll`, `EpollWait`, `IoUringEnter`) and
  the thread it starts (`Clone3`).
- `StdEnv` and `DlLoader` take a kernel: `StdEnv<K: Kernel = Linux>` and `DlLoader<K: Kernel = Linux>`,
  each with `with_kernel` and a value of its own name over `Linux`, as `StdFs` has. `Host<C, K>`'s
  environment and loader are `StdEnv<K>` and `DlLoader<K>`, and `parts!` fills both over the world's
  kernel. `RawCall` gains `StdEnv` and `DynamicLinker`, which a kernel admits or refuses, and
  `RAW_CALLS` a row for every call of both parts.
- `RAW_CALLS` has a row for every catalogue entry: one that makes no kernel call has an empty row.
  A row whose call may sleep on a word names `FutexWait`, and a spin's `Spin`. A kernel that
  answers `Err` from `enter` for a call with no failure now stops the program, where the calls
  that were not told before ran on.
- `parts!` hands the processes part the world's environment only when `env:` is given. Left to
  `Host`, the processes part reads the process's own variables as part of `processes.spawn`.
- `World` requires its five hooks (`enter_call`, `leave_call`, `enter_site`, `leave_site`,
  `reach_point`); `at` moves to `WorldExt`, which the prelude brings.
- `parts!` takes `kernel:` in place of `sites:`. `Parts`' type parameter `X: SiteObserver` is
  `K: Kernel`, and its field `sites` is `kernel`.
- `Host`'s clock is `ToldClock<C, K>`, not `C`: code that names `<Host as World>::Clock` as
  `SystemClock` no longer compiles. The clock's calls are catalogue entries (`clock.now`,
  `clock.sleep_by`, `clock.sleep_by_async`, `clock.ticks`, `clock.ticks_ordered`,
  `clock.tick_rate`), with markers in `clock_calls`, and a kernel is told each.
  `TickRateError` gains `Refused`, for a kernel that refuses `clock.tick_rate`.
- `TypedCall` moves from `worldports-host` to `worldports` (the host still re-exports it), and
  `TypedCall::new` takes the call's `CallFacts`.
- `SiteObserver` gains `enter_call` and `leave_call`, both with defaults; `Kernel` gains
  `leave_unwound`, with a default, and `Kernel::pidfd_spawn` answers the child's PID beside its
  pidfd.
- `Scheduler::block` takes the time the wait ends, `until: Timestamp`, before its predicate.
- A call of the files part on a descriptor of another part is entered before the descriptor is
  read, so its `EBADF` is told: a kernel that counted the files part's calls in 0.3 now counts
  those too.
- `Threads` requires `idle_hint`, and `Scheduler::wake_all` is now `advanced(to)`.
- `sites!` writes a private module, and one site name in two modules is refused.
- The ring's types name who may enter the ring: `Os::Ring<I>`, `Os::Completion<'r, I>`, `RingOp<'f, I>`,
  `OpKind<'f, I>`, `Slot<I>`, `FixedFile<I>` and `Completion<I>`, each ring method of `Os`, and the
  methods of `RingIdentity` that make and read a claim. A program that names no ring type is
  unchanged; one that does writes `RingOf<W>`, and an `Os` implementation takes the parameter.
- `RingOp` and `OpKind` are no longer `Send` or `Sync`.
- `RingConfig` has the new fields `buffers` and `sq_poll`, `RingStats` has `buffers`,
  `fixed_in_flight`, `unpinning` and `lost_buffers`, and `SendMeta` has `flags`: a literal that
  names every field needs them, or `..Default::default()`.
- `Net` requires four new associated types, `XdpUmem`, `XdpRx`, `XdpTx` and `Lookup`; a part that
  serves none of them names `Never`. `Os::Mapping` is bound by `Mapped`, an `unsafe` marker.
- `Net::recv_errqueue` and `recv_errqueue_by` answer a `TxReport` in place of a `TxStamp`, which is
  its `Stamp`.
- `IntoOwnedFd` and `IntoOwnedFdError` are in `worldports`, not `worldports-host`, and
  `LibcFd::from(OwnedFd)` is removed for `Os::adopt_fd`.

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
