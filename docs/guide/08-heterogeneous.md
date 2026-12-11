# The heterogeneous host: devices, older kernels and vendor libraries

worldports is built for one kind of machine: a Linux host with accelerators and smart network
cards attached. This chapter explains what that machine asks of a program, and the four things
worldports gives for it: the **device floor**, for code that runs on a device's own processor with
an older kernel; the **processor's features** on x86-64 and AArch64, as a value a test can
declare; **`LibraryFd`**, for a vendor library's own descriptors; and a rule for a vendor
library's **blocking calls**. It ends with what has not yet run on real hardware.

-----

## 1. The problem

Some terms first.

| Term | Meaning |
|---|---|
| **heterogeneous host** | a machine whose work runs on more than one kind of processor: the CPUs, and GPUs, network cards, DPUs and FPGAs attached to them |
| **DPU** | a *data processing unit*: a network card with its own Arm cores, memory and Linux, which runs programs beside the host (a BlueField, say) |
| **vendor library** | a device maker's C library (a GPU runtime, an RDMA verbs library), loaded with `dlopen` and called through function pointers |
| **completion channel** | a descriptor a vendor library hands out that turns readable when the device has finished work |
| **kernel floor** | the oldest Linux kernel a program accepts. worldports' floor is 7.0: every mainline feature up to 7.0 is assumed, never probed |
| **device floor** | an older floor for code on a device's own processor, whose vendor ships its own kernel |
| **CPU feature** | an optional instruction set a processor may have (AVX2 on x86-64, SVE on AArch64) |
| **CPUID** | the x86-64 instruction that reports the processor's features, by *leaf* and bit |
| **`AT_HWCAP`, `AT_HWCAP2`** | two words the Linux kernel hands every AArch64 process at start, one bit per feature the kernel has enabled ([`getauxval(3)`](https://man7.org/linux/man-pages/man3/getauxval.3.html)) |

A program on such a host touches the outside world through more doors than files and sockets. It
maps and pins memory a card will read by DMA, reads interface and device facts, drives `io_uring`
and NVMe passthrough, waits on a GPU runtime's completion channel, and may run part of itself on a
DPU's Arm cores. Each door brings a failure a unit test cannot reach:

- **A newer kernel feature on an older kernel.** The DPU's vendor image runs Linux 6.8. A program
  that writes its SPX quote journal with `RWF_ATOMIC` (an untorn write, Linux 6.11) gets an
  `EINVAL` from the kernel there, which says nothing about why, and only on the device.
- **Feature detection that a test cannot change.** Code that picks an AVX-512 pricing kernel with
  `is_x86_feature_detected!` always sees the build machine's processor. The fallback path for a
  machine without AVX-512 is never run until a customer's machine runs it.
- **A library's descriptor that blocks.** A completion channel a vendor library hands out is often
  a *blocking* descriptor. A plain `read` on it waits forever if the device never finishes, and the
  program's deadline means nothing.
- **A library call that blocks with no timeout.** Many vendor entries ("wait for the next event")
  have no timeout of their own. Called on the program's main loop, one stuck device stops
  everything else, including the operator's `SIGTERM`.

-----

## 2. The idea: every door of the host goes through the world

```text
   ┌──────────────────────────── the host (Linux 7.0+) ─────────────────────────────┐
   │                                                                                │
   │  CPUs:  x86-64 or AArch64      os.cpu_features() ─ CpuFeatures, a value        │
   │                                                                                │
   │  memory a device reads         os.mmap_*, mlock, mbind, iommufd_map,           │
   │                                dfl_port_dma_map (an FPGA's port)               │
   │                                                                                │
   │  GPU runtime, verbs library    loader.open / lookups; their descriptors as     │
   │  (vendor C libraries)          LibraryFd; their blocking calls on a world      │
   │                                thread, joined with a deadline                  │
   │                                                                                │
   │  NICs: RDMA, ethtool, DCB,     net.rdma_*, ethtool_*, dcb_get, phc_* ─ read    │
   │  a hardware clock (PHC)        at startup (chapter 05)                         │
   │                                                                                │
   │  NVMe drives                   ring nvme_read / nvme_write (chapter 06)        │
   │                                                                                │
   └───────────────┬────────────────────────────────────────────────────────────────┘
                   │ PCIe
   ┌───────────────▼──────── a DPU: its own Arm cores, its vendor's Linux 6.8 ──────┐
   │  the same program, started with Host::checked_on(DeviceFloor::BLUEFIELD)       │
   │  a call that needs a newer kernel answers Unsupported carrying BelowFloor      │
   └────────────────────────────────────────────────────────────────────────────────┘
```

The memory calls in the second row (mappings, pinning with `mlock`, NUMA placement with `mbind`,
and the IOMMU and FPGA DMA maps) are taught in [09](09-memory-random.md), and
the loader in [10](10-other-parts.md). Every arrow is a call on `w`, so a test, or a simulator, can stand in for each of them: declare a
machine without AVX-512, a kernel at 6.8, a completion channel that never fires. A device layer
that builds on worldports, with discovery, lifecycles and typed handles for GPUs, NICs, DPUs and
FPGAs, is coming separately; every call it makes to the kernel or a vendor library goes through
the world, which is why the world reaches as far as it does.

-----

## 3. How worldports does it

### 3a. The device floor

A [`DeviceFloor`](https://docs.rs/worldports/0.3.0/worldports/struct.DeviceFloor.html) names a
device and the oldest kernel it runs. worldports ships one,
`DeviceFloor::BLUEFIELD`, Linux 6.8. Code on the device starts with
[`Host::checked_on(floor)`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html#method.checked_on)
instead of `Host::checked()`: it checks once that the running kernel is the floor or newer, and
answers a `Host` over [`DeviceLinux`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.DeviceLinux.html),
the real kernel that knows its floor.

A device and a host of one architecture are one Rust target (both are `aarch64-unknown-linux-gnu`
on an Arm host), so the floor cannot be a compile-time choice; it travels in the kernel value. On
the plain host the floor compare folds away to nothing.

Each call that needs a feature newer than the floor checks it before the system call:

```text
   a call that needs feature F (since Linux F.since())
              │
              ▼
   kernel's floor ≥ F.since() ? ── yes ──► the system call, as on the host
              │ no
              ▼
   does the call have a stated fallback? ── yes ──► take it
              │ no
              ▼
   Err(io::Error { kind: Unsupported, payload: BelowFloor { feature: F, floor } })
```

| [`KernelFeature`](https://docs.rs/worldports/0.3.0/worldports/enum.KernelFeature.html) | Since | Below the floor |
|---|---|---|
| `ThreadPidfd` | 6.9 | `Threads::spawn` takes its fallback: the join waits without the thread's own pidfd |
| `PidfsIdentity` | 6.9 | `statx` of a pidfd is refused, since every pidfd would read as one inode |
| `AtomicWrite` (`RWF_ATOMIC`) | 6.11 | a write with `RwFlags::ATOMIC` is refused |
| `PidfdExitInfo` (`PIDFD_GET_INFO`) | 6.15 | `wait` is refused when the status must be read back from the pidfd: a worker's, or a child something else reaped |
| `WriteZeroes` (`FALLOC_FL_WRITE_ZEROES`) | 6.17 | an `fallocate` with `WRITE_ZEROES` is refused |

[`BelowFloor::of(&e)`](https://docs.rs/worldports/0.3.0/worldports/struct.BelowFloor.html) reads the
refusal back out of an `io::Error`, so a caller can tell "this device's kernel is too old for
this" from any other `Unsupported`. Without it, the `EINVAL` of section 1 would be the only clue.

### 3b. The processor's features, as a value

[`Os::cpu_features()`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#tymethod.cpu_features)
answers a [`CpuFeatures`](https://docs.rs/worldports/0.3.0/worldports/struct.CpuFeatures.html): the
features the processor has and the kernel enabled, on a machine of one
[`Arch`](https://docs.rs/worldports/0.3.0/worldports/enum.Arch.html). Each
[`CpuFeature`](https://docs.rs/worldports/0.3.0/worldports/enum.CpuFeature.html) is named as std's
detection names it (`"avx2"`, `"sve2"`), and the enum holds both architectures' features on every
target, so a test on an x86-64 laptop can declare an AArch64 machine.

On `Host` the set is read once per process: on x86-64 through std's detection (CPUID and
`XGETBV`), on AArch64 from `AT_HWCAP` and `AT_HWCAP2`, by the same rules std uses. The value also
runs the other way, which is what a simulator needs:

```text
   a declared machine                         what the program's probes would see
   ──────────────────                         ───────────────────────────────────
   CpuFeatures::from_features(X86_64, [..]) ─► .leaf(eax, ecx)  the CPUID words, [eax, ebx, ecx, edx]
   CpuFeatures::from_features(Aarch64, [..]) ─► .hwcap()        the AT_HWCAP / AT_HWCAP2 words

   the kernel's words                          the features they report
   ──────────────────                          ────────────────────────
   AT_HWCAP, AT_HWCAP2 ─► CpuFeatures::from_hwcap([..]) ─► .has(CpuFeature::Sve2), ...
```

A feature of another architecture is refused when a set is built (`ForeignFeature`), and `has` of
one answers `false`, so code cannot ask an x86-64 machine for SVE by mistake. Without the value,
the fallback path of section 1 runs only where the hardware happens to lack the feature.

### 3c. A vendor library's descriptor: `LibraryFd`

A [`LibraryFd`](https://docs.rs/worldports/0.3.0/worldports/struct.LibraryFd.html) borrows a
descriptor a C library handed out, so every part of the world can name it: the poller, `poll`,
the ring, and the network part's byte calls (it is a socket to every part). The raw number enters
only through `unsafe { LibraryFd::borrow_raw(fd) }`, whose promise is that the library keeps it
open while the borrow lives.

The library may have made the descriptor blocking, and worldports never changes another owner's
flags. It mostly does not need to: on `Host` every plain socket and pipe call, and an eventfd
read, passes the kernel a per-call no-wait flag (`MSG_DONTWAIT`, `RWF_NOWAIT`), so a plain `recv`
on a blocking channel still answers `Ok(None)` at once, and `recv_by` waits only until its
deadline (chapter [02](02-waiting.md)). File reads and syncs are not waits, and may block for the
device (chapter [04](04-files.md)).

**The one plain call that can wait: an eventfd write.** The kernel has no no-wait flag for a write
to an eventfd: `pwritev2` with `RWF_NOWAIT` on one answers `EOPNOTSUPP`. So
`Os::eventfd_write(&fd, n)` on an eventfd the library left blocking is a plain `write(2)`, and it
sleeps while the count is within `n` of its maximum (2^64 − 2) until a reader drains it. That
count is unreachable in practice, but the rule does not rest on "in practice": either take
ownership of the descriptor (a world that adopts it as its own makes it non-blocking, chapter
[02](02-waiting.md), section 3d), or `poll_by` it for room first.

**An accept never takes a `LibraryFd`.** The accepts (`tcp_accept`, `unix_stream_accept`) take
the network part's own listener type, which the world keeps non-blocking, and a `LibraryFd` is
not one: passing it is a compile error. A library's listening socket is therefore never accepted
on through the world, and `accept4(2)`, which has no per-call no-wait flag, never meets a blocking
description it did not make.

**In a simulated world, a library's descriptor is still a real one.** A test world may serve a
vendor library from fakes (chapter [15](15-simulation.md)), and the fake hands its caller numbers
to borrow as `LibraryFd`, with the same `unsafe` promise. So each number must be a real open
descriptor of the process: a kernel eventfd or socket the world made, which its parts know by its
number. Each part's
[`Descriptors::library_descriptor`](https://docs.rs/worldports/0.3.0/worldports/trait.Descriptors.html#tymethod.library_descriptor)
maps the number back to the world's own descriptor, and a number the world never made is refused,
never guessed at. A number the fake invented would break the caller's promise, whatever the
world's parts did with it.

### 3d. A vendor library's blocking call

Some entries block inside the library with no timeout of their own. worldports' rule is that such
an entry is never called on a caller's wait path. There are two ways to keep it off:

```text
   does the library hand out a descriptor that turns readable when the call would return?
        │
        ├─ yes ──► wait on that descriptor (a LibraryFd) with a deadline, then make
        │          the call, which now returns at once
        │
        └─ no ───► call the entry on a thread from w.threads().spawn, and wait for
                   the thread with join_by(deadline): Ok(None) at the deadline, and
                   the program decides what to do while the call is still stuck
```

The thread is the world's, so a simulator schedules it like any other, and its deadline is on the
world's clock. A handle dropped while its thread is still stuck detaches the thread and reports
the leak (`Leaked::Detached`, chapter [13](13-threads.md)); it never hangs the dropping thread.

-----

## 4. Usage

**Reading the processor's features, and declaring another machine's.** The first lines read this
machine; the rest build a machine a test declares.

```rust
use worldports::{Arch, CpuFeature, CpuFeatures, prelude::*};

let here = worldports_host::Host.os().cpu_features();
let expected = if cfg!(target_arch = "x86_64") { Arch::X86_64 } else { Arch::Aarch64 };
assert_eq!(here.arch(), expected);
// Another architecture's feature is never reported.
assert!(!here.has(if expected == Arch::X86_64 { CpuFeature::Sve } else { CpuFeature::Avx2 }));

// A DPU's Arm cores, as a test declares them: the words its kernel would hand the process.
let dpu = CpuFeatures::from_features(Arch::Aarch64, &[CpuFeature::Sve2, CpuFeature::Lse, CpuFeature::Aarch64Aes]).expect("AArch64's");
let [hwcap, hwcap2] = dpu.hwcap();
assert_eq!((hwcap, hwcap2), (1 << 0 | 1 << 1 | 1 << 3 | 1 << 8 | 1 << 22, 1 << 1));
let read = CpuFeatures::from_hwcap([hwcap, hwcap2]);
assert!(read.has(CpuFeature::Sve2) && read.has(CpuFeature::Neon)); // SVE2's bits imply Advanced SIMD

// An x86-64 machine without AVX-512: the CPUID leaf 7 words a probe would read.
let laptop = CpuFeatures::from_features(Arch::X86_64, &[CpuFeature::Avx2]).expect("x86-64's");
assert_eq!(laptop.leaf(7, 0), [0, 1 << 5, 0, 0]);
assert!(!laptop.has(CpuFeature::Avx512f));
```

Notice that the same type describes both architectures, and that reading the words back gives
the features they imply (Advanced SIMD, `neon`), as std's detection would.

**The device floor, run on this host.** A world on the BlueField floor refuses an atomic write before
it reaches the kernel, even though the kernel underneath is newer.

```rust
use std::io::{self, IoSlice};

use worldports::{BelowFloor, DeviceFloor, KernelFeature, KernelVersion, OpenOptions, RwFlags, prelude::*};
use worldports_host::Host;

let w = Host::checked_on(DeviceFloor::BLUEFIELD).expect("this kernel is 6.8 or newer");
let path = w.env().temp_dir().join(format!("spx-journal-{}", w.os().getpid().as_raw()));
let journal = w.fs().open(&path, OpenOptions::new().write(true).create(true))?;

let refused = w.fs().write_at_with(&journal, &[IoSlice::new(b"SPXW 6050.25")], 0, RwFlags::ATOMIC).unwrap_err();
assert_eq!(refused.kind(), io::ErrorKind::Unsupported);
let below = BelowFloor::of(&refused).expect("a floor refusal, not any other Unsupported");
assert_eq!((below.feature, below.floor), (KernelFeature::AtomicWrite, KernelVersion::new(6, 8)));
assert_eq!(refused.to_string(), "AtomicWrite needs Linux 6.11; this device's floor is 6.8");

// The same write without the flag is an ordinary write on the device too.
assert_eq!(w.fs().write_at_with(&journal, &[IoSlice::new(b"SPXW 6050.25")], 0, RwFlags::empty())?, 12);
w.fs().remove_file(&path)?;
# Ok::<(), io::Error>(())
```

Notice that the refusal names the feature and the floor, so the program can take another path (a
journal with a checksum per record, say) rather than guess at an `EINVAL`.

**A vendor library's descriptor and its blocking call.** A blocking socket pair stands in for the
library's completion channel; its `recv` stands in for the library's "wait for the next event"
entry, which has no timeout.

```rust
use std::{io, os::{fd::AsRawFd, unix::net::UnixDatagram}, time::Duration};

use worldports::{LibraryFd, prelude::*};

let w = worldports_host::Host;
let (device, channel_end) = UnixDatagram::pair()?; // both ends blocking, as a library leaves them
// SAFETY: `channel_end` stays open while `channel` lives.
let channel = unsafe { LibraryFd::borrow_raw(channel_end.as_raw_fd()) };

let mut buf = [0u8; 16];
assert_eq!(w.net().recv(&channel, &mut buf)?, None); // nothing yet, at once, on a blocking descriptor
device.send(b"cq")?;
let deadline = w.clock().now() + Duration::from_secs(5);
assert_eq!(w.net().recv_by(&channel, &mut buf, deadline)?, Some(2));

// The library's entry with no timeout: called on a world thread, waited for with a deadline.
let (device, library_end) = UnixDatagram::pair()?;
let mut call = w.threads().spawn("vendor-wait", move || library_end.recv(&mut [0u8; 16]))?;
let soon = w.clock().now() + Duration::from_millis(50);
assert!(w.threads().join_by(&mut call, soon)?.is_none()); // still stuck: the program goes on
device.send(b"event")?;
let later = w.clock().now() + Duration::from_secs(5);
let returned = w.threads().join_by(&mut call, later)?.expect("returned before the deadline");
assert_eq!(returned.expect("did not panic")?, 5);
# Ok::<(), io::Error>(())
```

Notice that the blocking descriptor never blocked a plain call, and that the stuck entry cost the
program a deadline, not its main loop.

-----

## 5. Guarantees and limits

**worldports promises:**

- `Host::checked_on(floor)` refuses a kernel older than the floor at startup with
  `KernelTooOld`, naming the floor; after that, each call above the floor answers `Unsupported`
  carrying `BelowFloor`, or takes the fallback the table in section 3a states.
- `cpu_features` answers what the processor has and the kernel enabled, by std's rules on both
  architectures, read once per process; a declared set answers the CPUID leaves and `AT_HWCAP`
  words a probe would read.
- A `LibraryFd` is a descriptor and a socket of every part, and a plain socket or pipe call or an
  eventfd read on it never blocks, whatever flags the library set. The exception is an eventfd
  write on an eventfd the library left blocking, which waits near the count's maximum
  (section 3c). An accept never takes a `LibraryFd`.

**It does not:**

- Decide which kernel a device runs. The floor is the program's declaration; `checked_on` only
  checks the running kernel against it.
- Know every device's floor. `BLUEFIELD` is the one it ships.
- Make a vendor library's own blocking entries non-blocking. It gives the two ways around them in
  section 3d; the program has to take one.
- Own a `LibraryFd`. The library closes it, and the `unsafe` borrow is the program's promise that
  it has not yet.

**What has not run on real hardware yet.** These paths compile, pass their unit tests (and loom
models and Miri, where those apply), and are linted for both architectures, but no test has run
them on the device they are for:

- **The AArch64 paths:** the cycle counter's `CNTVCT_EL0` and `CNTFRQ_EL0` reads and the barrier
  before `ticks_ordered` (chapter [03](03-time.md)), `cpu_features` read from `AT_HWCAP` and
  `AT_HWCAP2` on a real Arm processor, and `Host::checked_on` with its refusals and fallbacks on a
  BlueField DPU's own Arm cores. The floor logic itself runs anywhere, as the example above does
  on an x86-64 host.
- **NVMe passthrough** on a real NVMe character device (chapter [06](06-ring.md)): the tests cover
  the ring's books, the refusals and the command encoding, not a drive.
- **The PHC reads** (`phc_open`, `phc_gettime`, `phc_offset`) against a network card's hardware
  clock (chapter [05](05-net.md)).

-----

## 6. Checklist

- Code that may run on a DPU starts with `Host::checked_on(DeviceFloor::...)`, and handles
  `BelowFloor` where it uses a feature from the table in section 3a.
- No `is_x86_feature_detected!` or `getauxval`: features come from `w.os().cpu_features()`,
  and each feature-specific path has a test that declares a machine without it.
- Every descriptor a vendor library hands out is borrowed as a `LibraryFd` and waited on with a
  deadline, never read with a plain blocking `read`.
- Every library entry that blocks with no timeout runs on a world thread joined with
  `join_by(deadline)`, or behind a descriptor that says when it will return.
- Device and interface facts are read at startup, not on the hot path.
- Anything that relies on the AArch64, NVMe or PHC paths is tested on the target hardware
  before it is trusted.

-----

## 7. Further reading

- docs.rs: [`DeviceFloor`](https://docs.rs/worldports/0.3.0/worldports/struct.DeviceFloor.html),
  [`BelowFloor`](https://docs.rs/worldports/0.3.0/worldports/struct.BelowFloor.html),
  [`KernelFeature`](https://docs.rs/worldports/0.3.0/worldports/enum.KernelFeature.html),
  [`CpuFeatures`](https://docs.rs/worldports/0.3.0/worldports/struct.CpuFeatures.html),
  [`CpuFeature`](https://docs.rs/worldports/0.3.0/worldports/enum.CpuFeature.html),
  [`LibraryFd`](https://docs.rs/worldports/0.3.0/worldports/struct.LibraryFd.html),
  [`Host`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html),
  [`DeviceLinux`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.DeviceLinux.html).
- In this guide: [03 Time](03-time.md) for the cycle counter on both architectures;
  [13 Threads](13-threads.md) for spawn, `join_by` and leaks; [05 Net](05-net.md) for the
  interface and device facts; [06 The ring](06-ring.md) for NVMe passthrough;
  [12 Staying in the world](12-staying-in-the-world.md) for the lint that catches a stray
  `is_x86_feature_detected!`.
- Outside: [`getauxval(3)`](https://man7.org/linux/man-pages/man3/getauxval.3.html), the kernel's
  [AArch64 ELF hwcaps](https://docs.kernel.org/arch/arm64/elf_hwcaps.html),
  [`pwritev2(2)`](https://man7.org/linux/man-pages/man2/pwritev2.2.html) (`RWF_ATOMIC`), and
  std's [`is_x86_feature_detected!`](https://doc.rust-lang.org/std/macro.is_x86_feature_detected.html).
