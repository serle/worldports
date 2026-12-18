# Memory and randomness: pages you can count on, draws you can replay

This chapter teaches two parts of the world that every program on a busy host leans on. The first
is memory as the `Os` part hands it out: mappings, huge pages, NUMA placement, locking, memory
files and their seals, the calls that let a device reach memory, and the rule for a mapping of a
device's registers. The second is `Random`, the world's randomness: the kernel's bytes on `Host`,
and keyed streams that a simulated world draws from its seed so a failing run replays. Chapter
[01](01-worlds.md) introduced the parts; this chapter is the mechanics of these two.

-----

## 1. The problem

Some terms first. Each is used below only after it is defined here.

| Term | Meaning |
|---|---|
| **page** | the unit the processor and kernel manage memory in: 4 KiB on x86-64 and on most AArch64 kernels |
| **page table** | the per-process map from a virtual address to the physical page behind it, kept by the kernel and read by the processor |
| **TLB** | the processor's small cache of recent page-table answers; a miss costs a walk of the page table |
| **page fault** | the processor's trap into the kernel when an address has no physical page yet; the kernel finds a page, zeroes or reads it, and fills the table |
| **mapping** | a run of virtual addresses the kernel has promised to back, made by `mmap(2)`; *anonymous* when it is plain memory, *file-backed* when its pages are a file's |
| **resident** | a page that is in physical memory now, not yet to be faulted in and not swapped out |
| **huge page** | a page of 2 MiB or 1 GiB: one TLB entry covers 512 or 262,144 base pages |
| **NUMA node** | a group of processors with the memory closest to them; memory on another node is slower to reach |
| **DMA** | *direct memory access*: a device (a NIC, an NVMe drive, an FPGA) reading or writing host memory itself, with no processor involved |

Memory looks like the one thing a program does not need a world for: allocate, write, read. On a
machine where a hot thread prices SPX options while a NIC writes quotes into memory by DMA, four
things go wrong that a unit test never sees.

- **The first touch is slow, and it happens on the hot path.** A fresh mapping has no pages. The
  first write to each page faults into the kernel, which zeroes a page and fills the page table.
  A pricing loop that touches a new 64 MiB book during the market open pays every one of those
  faults then, not at startup.
- **The page moves away.** Under memory pressure the kernel may write a page out to swap, and the
  next touch faults it back from disk: milliseconds, on a path budgeted in microseconds.
- **The page is on the wrong node.** The kernel places a page on the node of the thread that
  first touched it. A book initialised by a startup thread on node 1 and read by a pricing thread
  pinned to node 0 crosses the interconnect on every miss.
- **The machine is not the one the code was written on.** Huge pages come from a pool an
  administrator sizes, and the pool on a test machine may be empty; transparent huge pages may be
  off; the limit on locked memory differs per user. Code that assumed one machine's settings
  fails on the next with an `ENOMEM` that names none of them.

Randomness has the opposite problem. A test that draws a random backoff, a random shard or a
random order of SPX strikes cannot be repeated: the next run draws differently, so a failure seen
once is gone. A simulator (chapter [15](15-simulation.md)) replays a failing run from its seed,
but only if every random draw the program made came from that seed too.

-----

## 2. The idea

### 2a. Memory: a mapping's life, made explicit

worldports does not hide memory behind an allocator. It hands out each step of a mapping's life
as a call on `w.os()`, so a program takes each step at the time it chooses (at startup, not on the
hot path), and a test or a simulator can answer each one.

```text
   mmap_anon / mmap_file           Reserved: addresses, no pages yet
          │
          ▼
   mbind (NUMA policy)             Placed: which node the pages will come from
   madvise_hugepage / HUGETLB      which page size they will be
          │
          ▼
   madvise_populate                Populated: every page faulted in now, at startup
          │
          ▼
   mlock / mlock2                  Locked: never written out to swap
          │
          ▼
   iommufd_map / dfl_port_dma_map  Reachable by a device: pinned, given a device address
          │
          ▼
   the hot path reads and writes through as_ptr()      no fault, no swap, the right node
          │
          ▼
   drop (one munmap)               gone; or leak(), kept for the rest of the process
```

Each arrow is optional, and the order matters in two places. A placement or a page size must be
set *before* the pages are faulted in, because the kernel applies policy at the fault: populate
first and the pages land wherever the populating thread was, at the base size. And a device must
be given the memory only after it is populated and locked, so the pages the device was told about
are the ones that stay.

### 2b. Huge pages: two kinds, both a host setting

A huge page cuts TLB misses for a large table that is read at random, such as an order book or a
volatility surface. Linux offers it two ways, and both depend on how the host is configured.

```text
   hugetlb (MAP_HUGETLB)                      transparent huge pages (THP)
   ─────────────────────                      ────────────────────────────
   a pool of huge pages the administrator     the kernel assembles a 2 MiB page from
   reserves (nr_hugepages per size)           ordinary memory when it can

   the mapping asks for the size              the mapping asks with MADV_HUGEPAGE,
   (MAP_HUGE_2MB, MAP_HUGE_1GB, or the        if the host's mode is "madvise"
   host's default size)                       ("always": every mapping; "never": none)

   pool empty ──► the mmap fails (ENOMEM)     no 2 MiB free run ──► base pages, silently
   or the first fault raises SIGBUS

   guaranteed huge, or refused                best effort: check what you got
```

What varies from host to host is the default hugetlb size, each pool's size, and the THP mode.
On an AMD Ryzen Threadripper PRO 9975WX under Linux 7.0, read with `cat` on 2026-12-11:

```text
   $ grep Hugepagesize /proc/meminfo
   Hugepagesize:    1048576 kB
   $ cat /sys/kernel/mm/hugepages/hugepages-2048kB/nr_hugepages
   0
   $ cat /sys/kernel/mm/hugepages/hugepages-1048576kB/nr_hugepages
   12
   $ cat /sys/kernel/mm/transparent_hugepage/enabled
   always [madvise] never
```

So here a bare `MAP_HUGETLB` asks for a **1 GiB** page (the default is a boot setting), a 2 MiB
hugetlb request finds an empty pool, and THP is given only where a mapping asks for it. The same
code on another host meets different answers, which is why worldports discovers none of them on
your behalf and refuses nothing in advance: each call answers as that host's kernel does, and the
program reads the settings it depends on at startup (section 3b).

### 2c. Memory files and seals

A **memfd** is an anonymous file that lives only in memory (`memfd_create(2)`). It has a
descriptor, so it can be sized, mapped, and sent to another process over a Unix socket, which
makes it the usual way to share a buffer. The danger in sharing is that the sender can still
change the buffer after the receiver has checked it. A **seal** is a promise the kernel enforces
on the file from then on, for every holder.

```text
   memfd_create(ALLOW_SEALING) ──► set_len(4096) ──► mmap, write the book ──► drop the writable map
                                                                                    │
   add_seals(SHRINK | GROW | WRITE | SEAL) ◄────────────────────────────────────────┘
          │
          ▼
   sealed: no one can resize it, write it, or add or remove a seal
   the receiver checks get_seals() and may then trust the bytes it reads
```

`WRITE` is refused (`EBUSY`) while any writable shared mapping of the file exists, which is why
the writer drops its mapping first.

### 2d. A device's view of memory

A device does not use the processor's page table. On a host with an **IOMMU** (the device-side
counterpart of the page table) each device sees memory through **IOVAs**, *I/O virtual
addresses*, which the IOMMU translates to physical pages.

```text
   your process                   the kernel                        the device
   ────────────                   ──────────                        ──────────
   mapping at 0x7f3a_0000_0000    pins the pages (they may not      DMA to IOVA 0x1000_0000
          │                       move or be swapped), charged         │
          │  iommufd_map(..)      against RLIMIT_MEMLOCK               ▼
          └──────────────────────► writes IOVA → page entries ───► IOMMU translates to the
                                  into the device's I/O table      same physical pages

   while mapped WRITEABLE, the device may write any byte at any moment:
   no Rust reference into the range may exist until iommufd_unmap returns
```

### 2e. A device's registers are not memory

A mapping of a device's registers (a PCI **BAR**, the window of registers a card exposes) looks
like memory and is not. A read of a status register may clear it; two writes of the same value
may ring a doorbell twice. The compiler and `memcpy` assume ordinary memory: they merge, split,
repeat or drop accesses freely.

```text
   ordinary memory                            a register page
   ───────────────                            ───────────────
   write 0 to 64 bytes ──► one memset         every write reaches the device, once
   (any width, any order)                     at the register's own width (u32 or u64)
                                              in program order: ptr::write_volatile

   read a u64 twice ──► may be one load       every read reaches it: ptr::read_volatile
```

### 2f. Randomness: a seed, keys and streams

A **random generator** turns a short secret, the **seed**, into a long run of bytes that look
random. worldports' generator is **ChaCha8**: the ChaCha cipher's block function with 8 rounds.
One block takes a 256-bit key and a 64-bit block counter, and mixes them with additions,
rotations and exclusive-ors into 64 bytes; the next block is the same key with the counter plus
one. The bytes are a pure function of the key, so the same seed always gives the same stream.

```text
   seed (32 bytes) ──► key ──┬── block(counter 0) ──► bytes 0..64
                             ├── block(counter 1) ──► bytes 64..128
                             └── ...

   a simulated world:
   run seed + stream key + where the call falls in its own thread ──► the stream's seed
                       ▲                       ▲
           the same for every thread    fixed by the thread's own code,
                                        not by how threads interleave
```

That last line is the point of keying. A part shared by threads answers `fill` in the order the
calls arrive, and the order the calls arrive depends on the schedule. A **stream** asked for with
a key is derived from the run's seed, the key, and the *calling thread's* own program order
(where the call falls among that thread's calls), so a thread draws the same values whichever
thread ran first. Draws from a stream are
plain arithmetic in the program's memory: no system call and no scheduling point.

-----

## 3. How worldports does it

### 3a. Mappings

[`Os::mmap_anon`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mmap_anon)
maps anonymous memory, and [`Os::mmap_file`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mmap_file)
maps a file or memfd. Each answers the world's
[`Mapping`](https://docs.rs/worldports/0.3.0/worldports/trait.Mapping.html), one run of pages
that is unmapped (one `munmap`) when dropped. Three rules shape it.

- **A mapping hands out no reference.** It gives a raw pointer,
  [`as_ptr`](https://docs.rs/worldports/0.3.0/worldports/trait.Mapping.html#tymethod.as_ptr), and
  its length. *What goes wrong without it:* a `&[u8]` into a mapping that lives across
  `w.os().munmap(..)` or `madvise(DontNeed)` would read freed or zeroed memory in safe code. So a
  reference is made only in the caller's own `unsafe` code, and ended before the next `Os` call
  on that range.
- **`MAP_FIXED` is refused** (`EINVAL`, nothing mapped) in `mmap_anon` and `mmap_file`. A fixed
  mapping silently replaces whatever was at those addresses, perhaps another library's memory;
  [`mmap_fixed`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mmap_fixed)
  does it only inside a reservation the caller already owns.
- **A huge-page mapping's length is whole huge pages.** `mmap_anon(4096, .., HUGETLB)` on the
  machine above maps 1 GiB, and the mapping's `len()` says so, so its one `munmap` covers what the
  kernel really mapped.

The calls that take a mapping take it by reference with a range of offsets in it:
`mprotect`, `msync` (with `MsyncFlags::SYNC`, a durability point for a file), `mseal` (no later
unmap, remap or protection change), `madvise` with an
[`Advice`](https://docs.rs/worldports/0.3.0/worldports/enum.Advice.html), and
[`madvise_populate`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.madvise_populate),
which faults the range in now. `munmap` takes the mapping by value and gives back the runs still
mapped either side of the range in an [`Unmapped`](https://docs.rs/worldports/0.3.0/worldports/struct.Unmapped.html);
a refused `munmap` hands the whole mapping back in a `HandBackError`, so nothing is lost.

A mapping you `mseal` can never be unmapped: its drop's `munmap` answers `EPERM`, and the run stays
mapped for the rest of the process. On `Host` the drop says so, telling its kernel
`Leaked::Unmappable` with the address, the length and the error, so a world that counts its
resources reports it. If keeping it is your intent, call
[`leak()`](https://docs.rs/worldports/0.3.0/worldports/trait.Leak.html#method.leak) on it
instead of dropping it: the keeping is then on purpose, and nothing is reported as a failure.

### 3b. Huge pages and what the host decides

- **hugetlb:** [`MapFlags::HUGETLB`](https://docs.rs/worldports/0.3.0/worldports/struct.MapFlags.html)
  asks for the host's default size; `MapFlags::PRIVATE.huge_shift(21)` names 2 MiB and
  `huge_shift(30)` 1 GiB. Add `MapFlags::NORESERVE` to map without reserving pages from the pool
  at `mmap` time, and accept that a later fault may then find the pool empty.
- **THP:** [`madvise_hugepage(map, range, true)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.madvise_hugepage)
  asks for transparent huge pages over a range, and `false` forbids them;
  [`madvise_collapse`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.madvise_collapse)
  asks the kernel to assemble them now. `prctl_set_thp_disable` turns THP off for the whole
  process. On x86-64 a THP of the usual size is 2 MiB of 2 MiB-aligned addresses, so only the
  aligned stretches of a range can become huge.
- **Checking what you got:** [`pagemap_scan`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.pagemap_scan)
  reads the page tables of a range, read-only, and reports runs of pages by category
  ([`PageCategories`](https://docs.rs/worldports/0.3.0/worldports/struct.PageCategories.html):
  `PRESENT`, `SWAPPED`, `HUGE`, …); [`mincore`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mincore)
  answers one byte per page, bit 0 set when resident.

The settings themselves are files: the program reads `/proc/meminfo`,
`/sys/kernel/mm/hugepages/*/nr_hugepages` and `/sys/kernel/mm/transparent_hugepage/enabled`
through `w.fs()` at startup, so a test can hand it another machine's answers. *What goes wrong
without it:* a library that reads them with `std::fs` sees only the machine it runs on, and the
test of "no 2 MiB pool" can never run.

### 3c. NUMA placement

A **memory policy** says which nodes a page may come from:
[`MemPolicy`](https://docs.rs/worldports/0.3.0/worldports/enum.MemPolicy.html) is `Default`
(the faulting thread's node), `Bind` (only these nodes), `Preferred`/`PreferredMany` (these
first), `Interleave`/`WeightedInterleave` (spread across them), or `Local`. A
[`NodeMask`](https://docs.rs/worldports/0.3.0/worldports/struct.NodeMask.html) is the set of nodes.

- [`mbind`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mbind) sets the
  policy of a range of one mapping, before it is populated. `MbindFlags::MOVE` also moves the
  pages already there.
- [`set_mempolicy`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.set_mempolicy)
  and `get_mempolicy` set and read the calling thread's default for every later fault.
- [`move_pages`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.move_pages)
  moves pages, or with no target nodes reports the node each page is on.

The nodes a host has are another startup fact (`/sys/devices/system/node/online`, through
`w.fs()`). A mask naming no online node is `EINVAL`.

### 3d. Locking

[`mlock`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mlock) keeps a range
resident: it faults the pages in and the kernel never writes them to swap.
[`mlock2(map, range, true)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.mlock2)
locks each page as it is first faulted instead. `mlockall` locks every page of the process, now
(`MlockAllFlags::CURRENT`) or as mapped (`FUTURE`). `mlock_stack` locks a hot thread's own stack,
which no world mapping holds, as named by `pthread_getattr_np`.

Locked memory is limited per process by `RLIMIT_MEMLOCK` unless the process holds
`CAP_IPC_LOCK`: past the limit `mlock` answers `ENOMEM`. Read both at startup with
`w.os().getrlimit(RlimitResource::Memlock)` and `w.os().capget()`. Note that memory pinned for a
device (section 3f) is charged against the same limit.

### 3e. Memory files and seals

[`memfd_create`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.memfd_create)
answers the world's descriptor. Every world lets it cross to the files part, so
`w.fs().set_len(&fd, n)` sizes it, and `w.os().mmap_file(&fd, ..)` maps it.
[`MemfdFlags`](https://docs.rs/worldports/0.3.0/worldports/struct.MemfdFlags.html) has
`ALLOW_SEALING` (without it, every seal is refused), `CLOEXEC`, `NOEXEC_SEAL`, and `HUGETLB` with
`huge_shift(n)` for a memfd of huge pages.
[`add_seals`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.add_seals) and
`get_seals` take [`Seals`](https://docs.rs/worldports/0.3.0/worldports/struct.Seals.html):
`SHRINK`, `GROW`, `WRITE`, `FUTURE_WRITE` (no *new* writable mapping, the existing ones keep
writing), `EXEC` and `SEAL` (no more seals). `memfd_secret` makes a file whose pages the kernel
removes from its own direct map; it answers `ENOSYS` where the host has secret memory off.

**A memfd as a dma-buf.** A **dma-buf** is the kernel's descriptor for a buffer that devices
share: one driver exports memory as a dma-buf, and another imports it by its descriptor (an RDMA
card registering it as a memory region, a GPU importing it as external memory). Host memory
becomes one through `/dev/udmabuf`:
[`udmabuf_create(&memfd, range)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.udmabuf_create)
answers a [`DmaBuf`](https://docs.rs/worldports/0.3.0/worldports/struct.DmaBuf.html) over those
pages of the memfd, close-on-exec. It is the one type a device library's import call takes, so
the descriptor says what it is wherever it goes; a crate above lends its number
(`buf.lend_fd()?`) or gives it away (`buf.into_owned_fd()`) as chapter
[11](11-calls.md), section 3i, says. A dma-buf a device exported comes in through `adopt_fd`
and `DmaBuf::from_exported`.

```text
   memfd (sealed SHRINK)                udmabuf_create(&fd, 4096..12288)        a device library
   ┌──────┬──────┬──────┬──────┐        ┌─────────────┐                         ibv_reg_dmabuf_mr(
   │ p0   │ p1   │ p2   │ p3   │ ─────► │ DmaBuf      │ ── lend_fd() ─────────►   .., fd, ..)
   └──────┴──────┴──────┴──────┘        │ size 8192   │                         reads the number,
            └── the same pages ──────── │ pages p1,p2 │                         keeps the pages
                                        └─────────────┘                         registered
```

The rules, each measured on kernel 7.0 without privilege:

| The memfd or the range | Answer |
|---|---|
| sealed `SHRINK`, not `WRITE` or `FUTURE_WRITE`; whole pages inside the file | a `DmaBuf`; a byte written through a mapping of the memfd is read through a mapping of the dma-buf, and the memfd can no longer shrink (`EPERM`) |
| no `SHRINK` seal, or a write seal | `EINVAL` |
| a range not of whole pages, empty, or past the file's end | `EINVAL` |
| a file that is no memfd (a `/dev/shm` file, a tmpfile) | `EINVAL`; a secret memfd: `EBADFD` |
| a hugetlb memfd | its pages are huge, and a range of any whole base pages inside them is taken; `ENOMEM` when the pool has no page to give |
| more than the `udmabuf` module's `size_limit_mb` | `EINVAL`. The limit is 64 MiB by default; only root changes it, and it is readable in `/sys/module/udmabuf/parameters/size_limit_mb` |
| a program with no access to `/dev/udmabuf` | `EACCES` (the node is root's and the `kvm` group's on most hosts) |

The pages a dma-buf holds are not charged to `RLIMIT_MEMLOCK`: a limit of one page still made
one of 64 MiB, and forty of them over one memfd. The dma-buf heaps (`/dev/dma_heap/*`, memory a
heap allocates as a dma-buf with no memfd) are not in the contract: on the guide's machine only
root may open them.

### 3f. Device memory: IOMMUFD and an FPGA port

The contract has the calls a device layer needs to give a device memory, each `unsafe`:

| Call | What it does |
|---|---|
| [`iommufd_map`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.iommufd_map) | maps a range of a mapping into an IOMMUFD address space (an *IOAS*) at an IOVA, pinning the pages |
| `iommufd_unmap` | removes it |
| `iommufd_iova_ranges` | the IOVA ranges an IOAS can map, and the alignment a map needs |
| `iommufd_option` | reads or sets an IOMMUFD option: how pinned pages are charged, whether an IOAS uses huge pages |
| [`dfl_port_dma_map`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.dfl_port_dma_map) | maps a range for an FPGA's accelerator behind a DFL port (`/dev/dfl-port.N`), and answers the IOVA it gave it |
| `dfl_port_dma_unmap` | removes it |
| `vfio_map_dma`, `vfio_unmap_dma` | the same over a VFIO type 1 container |
| `iommufd_map_file` | maps a range of a memfd or of a VFIO dma-buf, rather than of a mapping |

They are `unsafe` for two reasons, stated in each call's `# Safety`. The descriptor must be the
device the call is for: an `ioctl` request number means something else to another driver, which
may write past the argument. And while a range is mapped writable, the device may write any byte
at any moment, so no Rust reference may point into it until the unmap returns. *What goes wrong
without it:* a `&[u8]` the compiler assumes is unchanging, read while a NIC writes, is undefined
behaviour, and the optimiser may hoist or merge the reads.

The VFIO maps have run over a real IOMMU group. The IOMMUFD and DFL calls have not run on hardware:
on the Threadripper machine the guide's numbers come from, `/dev/iommu` is root's and there is no
DFL port. So there is no compiled example of any of them in this chapter.

### 3g. The device-page rule

[`Mapping`'s docs](https://docs.rs/worldports/0.3.0/worldports/trait.Mapping.html#a-device-page)
state the rule for a mapping of registers (an `mmap_file` of a PCI BAR's `resource` file, a UIO
or VFIO region):

- access it only by `ptr::read_volatile` and `ptr::write_volatile` of the register's own width,
  one aligned access per call, never torn into narrower ones nor merged with a neighbour's;
- never [`zero`](https://docs.rs/worldports/0.3.0/worldports/trait.Mapping.html#tymethod.zero)
  it, `madvise` it, `mlock` it, or copy it as bytes. The kernel refuses most advice on such a
  mapping, and a lock of it has no effect and no error.

The example is `no_run` because it needs root and a PCI device; the path and the register offset
are placeholders for your card's.

```rust,no_run
use std::{io, ptr};

use worldports::{MapFlags, OpenOptions, Prot, prelude::*};

/// Reads a card's 32-bit status register at offset 0x10 of its BAR 0.
fn status<W: World>(w: &W) -> io::Result<u32> {
    let bar = w.fs().open("/sys/bus/pci/devices/0000:01:00.0/resource0", OpenOptions::new().read(true).write(true))?;
    let regs = w.os().mmap_file(&bar, 0, 4096, Prot::READ_WRITE, MapFlags::SHARED)?;
    // SAFETY: offset 0x10 is inside the 4 KiB page mapped above and 4-byte aligned; the register
    // is 32 bits wide, so one volatile u32 read is one access the device sees.
    Ok(unsafe { ptr::read_volatile(regs.as_ptr().add(0x10).cast::<u32>()) })
}
# let _ = status::<worldports_host::Host>;
```

### 3h. `Random`

[`Random`](https://docs.rs/worldports/0.3.0/worldports/trait.Random.html) is a small part, shaped
like `Clock`: one kernel call and what is derived from it.

- [`fill(buf)`](https://docs.rs/worldports/0.3.0/worldports/trait.Random.html#tymethod.fill) is
  the only call an implementation must write: on `Host` it is `getrandom(2)` with `GRND_NONBLOCK`,
  so it never waits.
- [`next_u64()`](https://docs.rs/worldports/0.3.0/worldports/trait.Random.html#method.next_u64)
  is a `fill` of 8 bytes.
- [`stream(key)`](https://docs.rs/worldports/0.3.0/worldports/trait.Random.html#method.stream)
  answers a [`RandomStream`](https://docs.rs/worldports/0.3.0/worldports/struct.RandomStream.html):
  by default seeded from 32 bytes of `fill`; in a simulated world, from the run's seed, the key and
  the calling thread's own program order, as in section 2f.

`RandomStream` is ChaCha8 over a 256-bit key and a 64-bit block counter.
[`RandomStream::from_seed`](https://docs.rs/worldports/0.3.0/worldports/struct.RandomStream.html#method.from_seed)
makes one directly, and `next_u64` and `fill` draw from it. It is a value, not a handle, and it is
deliberately not `Clone`: a copy would repeat its draws. For the same reason, a forked child that
draws from a stream it inherited repeats its parent's draws. Its `Debug` shows only the block
counter, never the key. Its block function is checked against RFC 8439's ChaCha20 test vector
when run at ChaCha20's ten double rounds.

[`LibcRandom`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcRandom.html) is
`Host`'s part: zero-sized over `Linux`, retrying a short read or `EINTR`, announcing
`random.fill` to its `Kernel` like every typed call. Since it uses `GRND_NONBLOCK`, a kernel whose
random generator is not yet seeded (very early in boot) answers `EAGAIN` to every `fill`. So
[`Host::checked()`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html#method.checked)
asks once at startup and refuses such a machine with
[`StartupError::RandomUnseeded`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.StartupError.html#variant.RandomUnseeded).
*What goes wrong without it:* the first `fill` fails at some later call site, with an error that
says nothing about boot. [`NoRandom`](https://docs.rs/worldports/0.3.0/worldports/struct.NoRandom.html)
answers `Unsupported` to everything.

**Where the draws must come from.** Chapters [15](15-simulation.md), [12](12-staying-in-the-world.md)
and [17](17-conformance.md) all rely on one rule: every random value a world-bound program uses
comes from `w.random()`. A draw from anywhere else (`rand::thread_rng()`, a `HashMap` with its
default hasher, which seeds itself from the kernel) differs between two runs of one seed, and the
replay no longer follows the run it was meant to repeat. Give each thread its own `stream(key)`,
and hand a task given to a pool a `from_seed` seed drawn by the task's creator, so the draws do
not depend on which thread runs first.

-----

## 4. Usage

**A book made ready at startup.** Map it, populate it, lock it, and check that every page is
resident, all before the hot path runs.

```rust
use std::io;

use worldports::{MapFlags, Prot, RlimitResource, prelude::*};
use worldports_host::Host;

fn ready_book<W: World>(w: &W, len: usize) -> io::Result<worldports::MappingOf<W>> {
    let os = w.os();
    let book = os.mmap_anon(len, Prot::READ_WRITE, MapFlags::PRIVATE)?;
    os.madvise_populate(&book, 0..len, true)?; // fault every page in now, writable
    let limit = os.getrlimit(RlimitResource::Memlock)?.soft;
    if limit.is_none_or(|l| l >= len as u64) {
        os.mlock(&book, 0..len)?; // never swapped out
    }
    Ok(book)
}

let w = Host;
let page = w.os().page_size().get();
let book = ready_book(&w, 16 * page)?;
let mut resident = vec![0u8; 16];
w.os().mincore(&book, 0..16 * page, &mut resident)?;
assert!(resident.iter().all(|b| b & 1 == 1));
// SAFETY: offset 0 is inside the writable run, and no reference into it exists.
unsafe { book.as_ptr().cast::<u64>().write(450_000) }; // SPX 4500.00, in cents
# Ok::<(), io::Error>(())
```

Notice that the book is written through a raw pointer, never a slice, and that the lock is
attempted only within `RLIMIT_MEMLOCK`: past it, `mlock` answers `ENOMEM`.

**Huge pages, where the host has them.** A 2 MiB hugetlb page if the pool has one, else a THP
request, else base pages; and a scan to see what came back.

```rust
use std::io;

use worldports::{MapFlags, PageCategories, PageScan, Prot, prelude::*};
use worldports_host::Host;

const MIB2: usize = 2 << 20;

/// Maps `len` bytes for a volatility surface, preferring huge pages.
fn surface<W: World>(w: &W, len: usize) -> io::Result<worldports::MappingOf<W>> {
    let os = w.os();
    let hugetlb = MapFlags::PRIVATE.huge_shift(21); // 2 MiB pages from the pool
    match os.mmap_anon(len, Prot::READ_WRITE, hugetlb) {
        Ok(map) => return Ok(map),
        Err(e) if e.raw_os_error() == Some(libc::ENOMEM) => {} // this host's 2 MiB pool is empty
        Err(e) => return Err(e),
    }
    let map = os.mmap_anon(len, Prot::READ_WRITE, MapFlags::PRIVATE)?;
    match os.madvise_hugepage(&map, 0..len, true) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {} // a kernel with THP compiled out
        Err(e) => return Err(e),
    }
    os.madvise_populate(&map, 0..len, true)?;
    Ok(map)
}

let w = Host;
let map = surface(&w, 2 * MIB2)?;
assert!(map.len() >= 2 * MIB2 && map.len() % MIB2 == 0);
let scan = PageScan::new().all_of(PageCategories::HUGE).returned(PageCategories::HUGE);
let report = w.os().pagemap_scan(&map, 0..map.len(), &scan)?;
let huge: usize = report.regions.iter().map(|r| r.range.len()).sum();
assert!(huge <= map.len()); // how much is huge is the host's answer, not the program's
# Ok::<(), io::Error>(())
```

Notice that the program never asserts it got huge pages: the empty pool and the THP mode are the
host's. It tries in order and then measures, and a test can make each branch run by answering
`ENOMEM` or `EINVAL` from a `Kernel` wrapper (chapter [01](01-worlds.md), section 3e).

**A sealed buffer.** The writer fills a memfd, drops its writable mapping, and seals it; after
that, no holder of the descriptor can change it.

```rust
use std::io;

use worldports::{MapFlags, MemfdFlags, Prot, Seals, prelude::*};
use worldports_host::Host;

let (w, page) = (Host, 4096);
let os = w.os();
let fd = os.memfd_create(c"spx-strikes", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
w.fs().set_len(&fd, page)?;
let map = os.mmap_file(&fd, 0, page as usize, Prot::READ_WRITE, MapFlags::SHARED)?;
// SAFETY: offset 0 is inside the run and the file, no reference into it exists, and no other
// mapping of the memfd exists yet.
unsafe { map.as_ptr().cast::<u32>().write(4500) };
let seals = Seals::SHRINK | Seals::GROW | Seals::WRITE | Seals::SEAL;
assert_eq!(os.add_seals(&fd, seals).unwrap_err().raw_os_error(), Some(libc::EBUSY)); // still mapped writable
drop(map);
os.add_seals(&fd, seals)?;
assert!(os.get_seals(&fd)?.contains(seals));
assert_eq!(w.fs().set_len(&fd, 2 * page).unwrap_err().raw_os_error(), Some(libc::EPERM));
let ro = os.mmap_file(&fd, 0, page as usize, Prot::READ_WRITE, MapFlags::SHARED);
assert_eq!(ro.unwrap_err().raw_os_error(), Some(libc::EPERM));
let ro = os.mmap_file(&fd, 0, page as usize, Prot::READ, MapFlags::SHARED)?;
// SAFETY: a read-only mapping of a file whose contents are sealed: nothing can write it.
assert_eq!(unsafe { ro.as_ptr().cast::<u32>().read() }, 4500);
# Ok::<(), io::Error>(())
```

Notice the first `add_seals`: `WRITE` is refused while the writer's own shared mapping exists,
which is the kernel making sure the seal is true when it is set.

**Draws that replay.** A seeded randomness part, swapped into `Host`'s world with `parts!`. Two
worlds with one seed draw the same values, and a keyed stream does not depend on what was drawn
from the part before it.

```rust
use std::{io, sync::{Arc, Mutex, PoisonError}};

use worldports::{Random, RandomStream, Scheduled, Threads, prelude::*};
use worldports_host::parts;

/// Randomness from a seed: `fill` draws the next bytes of one stream; `stream(key)` depends on
/// the seed and the key alone.
#[derive(Clone)]
struct Seeded {
    seed: [u8; 32],
    draws: Arc<Mutex<RandomStream>>,
}

impl Seeded {
    fn new(seed: [u8; 32]) -> Self {
        Self { seed, draws: Arc::new(Mutex::new(RandomStream::from_seed(seed))) }
    }
}

impl Random for Seeded {
    fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
        self.draws.lock().unwrap_or_else(PoisonError::into_inner).fill(buf);
        Ok(())
    }
    fn stream(&self, key: u64) -> io::Result<RandomStream> {
        let mut seed = self.seed;
        for (byte, k) in seed.iter_mut().zip(key.to_le_bytes()) {
            *byte ^= k;
        }
        Ok(RandomStream::from_seed(seed))
    }
}

/// Its draws never block, so any `Threads` schedules it.
impl<T: Threads> Scheduled<T> for Seeded {}

/// Picks the order to re-price the SPX strikes in: a shuffle from the world's randomness.
fn reprice_order<W: World>(w: &W, strikes: &mut [u32]) -> io::Result<()> {
    let mut s = w.random().stream(0x5158)?; // this caller's own stream
    for i in (1..strikes.len()).rev() {
        let j = (s.next_u64() % (i as u64 + 1)) as usize;
        strikes.swap(i, j);
    }
    Ok(())
}

let strikes = [4400, 4450, 4500, 4550, 4600];
let (a, b) = (parts! { random: Seeded::new([42; 32]) }, parts! { random: Seeded::new([42; 32]) });
let (mut x, mut y) = (strikes, strikes);
b.random().next_u64()?; // a draw on the part first: the keyed stream does not see it
reprice_order(&a, &mut x)?;
reprice_order(&b, &mut y)?;
assert_eq!(x, y); // one seed, one order
# Ok::<(), io::Error>(())
```

Notice the stray `next_u64` on `b`: it moved `b`'s shared stream, but `reprice_order` asked for a
keyed stream, so the two orders still agree. A simulated world derives its streams the same way
from its run's seed, plus the calling thread's own program order (section 2f), which is what lets
a printed seed replay a failing run.

-----

## 5. Guarantees and limits

- **Every memory call answers as the host's kernel does.** `Host` adds no policy: no check of the
  huge page pool, no fallback from hugetlb to THP, no retry. The few rules it adds are written in
  the trait's docs: `MAP_FIXED` refused outside `mmap_fixed`, a huge mapping's length rounded to
  whole pages, a refused `munmap` handing the mapping back.
- **A mapping is never reachable through a reference worldports made.** Every byte goes through
  `as_ptr` in the caller's `unsafe` code, and every call that changes contents by raw address
  (`process_madvise_discard`, the IOMMU and DMA maps) is `unsafe` itself.
- **Nothing is discovered for you.** The default huge page size, each pool, the THP mode, the
  online nodes and the lock limit are the host's; read them through the world at startup.
- **The IOMMUFD and DFL calls are untested on hardware here.** They are typed `ioctl`s whose
  argument layouts are checked at compile time against the kernel's sizes; they have not run
  against a real IOMMUFD or FPGA port yet.
- **`RandomStream` is reproducible, not secret-keeping.** It is ChaCha8 and its `Debug` hides its
  key, but worldports makes no claim of cryptographic strength for it: for keys and nonces, use
  `fill`, which is the kernel's generator on `Host`.
- **The part's own order is the schedule's.** `fill` and `next_u64` on a shared part draw in the
  order calls arrive; only keyed streams are independent of the interleaving.

-----

## 6. Checklist

- Is every mapping the hot path uses populated (and, where it must not be swapped, locked) at
  startup, not on first touch?
- Are `mbind` and the huge-page request made *before* `madvise_populate`?
- Does the code handle an empty huge page pool (`ENOMEM`) and a THP request that gives base
  pages, and measure what it got with `pagemap_scan` or `smaps`?
- Are the host's settings (pools, THP mode, nodes, `RLIMIT_MEMLOCK`) read through `w.fs()` and
  `w.os()`, so a test can declare another host?
- Is every write into a mapping through `as_ptr`, with no reference held across an `Os` call?
- Is a mapping of device registers touched only by volatile accesses of the register's width?
- Does every random value come from `w.random()`, with a keyed `stream` per thread?
- Does `main` call `Host::checked()` and report `RandomUnseeded`?

-----

## 7. Further reading

- [`Os`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html), its "Mappings and
  references" section, and [`Mapping`](https://docs.rs/worldports/0.3.0/worldports/trait.Mapping.html).
- [`Random`](https://docs.rs/worldports/0.3.0/worldports/trait.Random.html),
  [`RandomStream`](https://docs.rs/worldports/0.3.0/worldports/struct.RandomStream.html) and
  [`LibcRandom`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcRandom.html).
- In this guide: [15 Simulation](15-simulation.md) for seeds and replay;
  [12 Staying in the world](12-staying-in-the-world.md) for the lint that flags randomness from
  outside the world; [08 Heterogeneous hosts](08-heterogeneous.md) for the devices these memory
  calls serve; [16 Fork](16-fork.md) for what a forked child inherits.
- Man pages: [`mmap(2)`](https://man7.org/linux/man-pages/man2/mmap.2.html),
  [`madvise(2)`](https://man7.org/linux/man-pages/man2/madvise.2.html),
  [`mbind(2)`](https://man7.org/linux/man-pages/man2/mbind.2.html),
  [`mlock(2)`](https://man7.org/linux/man-pages/man2/mlock.2.html),
  [`memfd_create(2)`](https://man7.org/linux/man-pages/man2/memfd_create.2.html),
  [the kernel's dma-buf documentation](https://docs.kernel.org/driver-api/dma-buf.html),
  [`getrandom(2)`](https://man7.org/linux/man-pages/man2/getrandom.2.html).
- Kernel docs: [HugeTLB pages](https://docs.kernel.org/admin-guide/mm/hugetlbpage.html),
  [transparent huge pages](https://docs.kernel.org/admin-guide/mm/transhuge.html),
  [NUMA memory policy](https://docs.kernel.org/admin-guide/mm/numa_memory_policy.html),
  [IOMMUFD](https://docs.kernel.org/userspace-api/iommufd.html).
- [RFC 8439](https://www.rfc-editor.org/rfc/rfc8439), the ChaCha block function.
