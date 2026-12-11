# Files and the real disk: storage a test can stand in for

This chapter covers the `Fs` part: the door through which a program reads and writes files, asks
a file for its storage facts, and makes what it wrote survive a crash. It builds up from what
happens to a byte between `write` and the disk, then shows the calls worldports gives for each
step: positional reads and writes with per-call flags, `statx` and its direct-I/O and
untorn-write facts, the durability calls, and `Reach`, the answer to "does this world touch a
real device?". It ends with what a device's older kernel refuses, and why it says so in a typed
error.

-----

## 1. The problem

Take a small, ordinary piece of code: a service that records the closing SPX (S&P 500 index)
level each evening and must still have it after a power cut.

```text
std::fs::write("spx.close.tmp", "5912.25")?;
std::fs::rename("spx.close.tmp", "spx.close")?;
```

Three things go wrong with it, and no unit test can show any of them.

- **It is not durable.** Both calls answer `Ok` once the kernel has the bytes in memory. A power
  cut a second later can lose the file's contents, the rename, or both. The fix is a sync (defined
  below) at the right two places, and the code that handles a failed sync is exactly the code no
  test reaches, because a real `fsync` almost never fails on a developer's machine.
- **It cannot be faulted.** The test that matters is "the disk said `EIO` on the sync: does the
  service refuse to report the close as saved?" With `std::fs` called directly there is nowhere to
  inject that answer. (Section 2b says which tool reaches a sync.)
- **It hides waits.** A read of a file whose pages are not in memory waits for the disk: for
  microseconds on an NVMe drive, for seconds on a disk that is failing. An event loop that serves
  an order book and reads a file "quickly" between messages stalls every client when the read
  misses. Setting `O_NONBLOCK` on the file does not help: Linux ignores it for regular files
  ([`open(2)`](https://man7.org/linux/man-pages/man2/open.2.html): "has no effect for regular files
  and block devices").

worldports answers all three with one idea: the program's files are a part of its world,
`w.fs()`, and every storage call goes through it.

-----

## 2. The idea

### 2a. Where a written byte lives

Four terms first.

- The **page cache** is the kernel's in-memory copy of file contents. A `write` copies bytes into
  it and returns; the kernel writes them to the device later (**writeback**). A read that finds
  its pages in the cache never touches the device.
- A device has its own **volatile write cache**: memory on the drive, which a power cut also
  loses.
- A **durability point** is a call whose success means the data survives a crash: the kernel has
  written it to the device and asked the device to flush its own cache. `fsync(2)` makes a file's
  data and metadata durable; `fdatasync(2)` makes the data durable, with only the metadata needed
  to read it back (its size).
- **Positional I/O** names the offset in each call (`pread`, `pwrite`). It moves no shared file
  cursor, so threads can share one open file without a lock.

```text
   program                kernel                         device
  ─────────            ─────────────────            ─────────────────────────
  write_at ──copy──►   page cache (dirty)  ─writeback─►  volatile cache  ─flush─►  media
                         │                                                          ▲
  read_at ◄── hit ───────┘ (a miss waits for the device)                            │
                                                                                     │
  sync_data / sync_all / a DSYNC write ── writeback, then flush ─────────────────────┘
                                          (a durability point: survives power loss)
  sync_file_range ── writeback only, no flush: NOT a durability point
```

A name is data too. Creating, renaming and removing a file changes its **directory**, and that
change is durable only once the directory itself is synced. So a durable publish is always three
steps: make the new file's bytes durable, rename it into place, then sync the directory. What a
crash leaves behind depends on the last step that finished:

```text
   the program                                  a crash after this step leaves, after reboot
   ───────────────────────────────────────      ──────────────────────────────────────────────────
   write_at(tmp, "5912.25")                     spx.close: the old level. tmp: absent, empty or
                                                partial (nothing is durable yet)
   1. sync_data(tmp)                            spx.close: the old level. tmp's bytes are durable,
                                                but its name may be lost (the directory is not synced)
   2. rename_at(tmp -> spx.close)               spx.close: the old level OR the new one; the rename
                                                is in memory until the directory is synced
   3. sync_all(dir)                             spx.close: "5912.25". Only now may the service
                                                report the close as saved
```

The order of steps 1 and 2 matters too. Renamed before its bytes are durable, the new name can
reach the disk (writeback of the directory can happen at any time) while the bytes do not, and a
crash leaves `spx.close` empty: the old level is gone and the new one never arrived.

### 2b. A door the test can hold

`Fs` is a trait with one method per storage call. In production the world is `Host`, whose files
part, `StdFs`, makes each call the `std::fs` function or the system call of the same name, at
zero cost. A test gives the world another files part (an in-memory one, say), or keeps `Host`'s
own over a faulting kernel (the `Kernel` seam of chapter [01](01-worlds.md), section 3e), and the
program does not change.

```text
  your code:   w.fs().write_at(&log, bytes, at)
                      │
        ┌─────────────┼──────────────────────────────────────────┐
        ▼             ▼                                          ▼
   Host: StdFs   Host::with_kernel(Faulty): StdFs<Faulty>    a simulated Fs
   pwrite(2)     pwrite(2), unless the kernel answers EIO    a write into a model
                 for this one call (not for a sync: below)   that a crash can revert
```

**A faulting kernel does not reach the syncs.** It reaches every call that goes through
`Kernel::enter`: the positional reads and writes, `statx`, `fallocate`, `renameat2` and the rest
of section 5's list. On `Host`, `sync_all` and `sync_data` are not among them: they make the
system call directly, after asking the kernel only `admits_real(RawCall::StdFile)`, the question
that covers every `std::fs`-level call at once and whose refusal is `Unsupported`, not `EIO`. A kernel
can refuse a sync, but only with `Unsupported`; no `Kernel` can make it answer `EIO`. So the
headline test of section 1, "the disk said `EIO` on the sync", uses a different tool: **fault the
sync with a wrapper files part armed at a labelled site**. The program labels its sync
(`w.at(sites::SYNC_CLOSE).sync_data(&tmp)`); the test's world, a `parts!` mix, holds a files part that
forwards every call to `StdFs` and answers `EIO` from the sync while armed, and the world arms it
when the program enters that site. Chapter [11](11-calls.md), section 4, builds that test in
full.

### 2c. Is this storage real?

Some facts belong to a real device, not to a world. Take a storage library with a **write-back
gate** for each drive: the one place that tracks which writes to that drive have been flushed, and
answers "durable" only after the flush. A gate over one NVMe drive must be shared between every
world that reaches the drive, or two gates could each report "durable" for writes the drive has
not flushed. But a simulated world's disk is
its own, and sharing its gate with the machine's would couple a test to whatever else the machine
is doing. So the library must ask: does this world's storage reach a real device?

```text
                 reaches_real_device(&w)?
                          │
          is w.fs().reach() a claim of "simulated"
          made by W::Fs itself?
             │                          │
            yes                         no (REAL, or a claim made by another type)
             │                          │
   keep the fact in the world's    keep the fact in a process static:
   own cells: this disk is the     every world over the machine's storage
   world's alone                   shares one gate per device
```

The answer must be hard to get wrong in the dangerous direction. A wrong "real" only costs
isolation: a test shares the machine's gate. A wrong "simulated" opens a second gate over one real
device, which can release a false "durable". So "simulated" is the claim that needs `unsafe`, and
it is bound to the type that makes it.

-----

## 3. How worldports does it

### 3a. The part and its handles

[`Fs`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html) is reached as `w.fs()`. Each
call mirrors the `std::fs` function or the system call of the same name and answers as it does:
a missing file is `ErrorKind::NotFound`, as in std. Every call but one has a default that answers
`Unsupported`, so a test double implements only what its test reaches. The one required call is
`reach` (section 3e).

An open file (`Fs::File`) and an open directory (`Fs::Dir`) are **inert handles**: values with no
methods of their own. Every operation is a part call that takes the handle,
`fs.read_at(&file, buf, at)`. *What goes wrong without it:* if `read_at` were the file's own
method, a simulator could fault it only by wrapping the file type, which `Host`'s own logic never
sees. Code that wants `std::io` gets it from the part:
[`Fs::reader`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.reader) and
[`Fs::writer`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.writer) give an
`io::Read + io::Seek` and an `io::Write + io::Seek` whose every call is the part's `read_at` or
`write_at`.

### 3b. Positional I/O, with flags per call

[`read_at`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.read_at) and
[`write_at`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.write_at) are
`pread(2)` and `pwrite(2)`. They take `&File`, so two threads can write disjoint records of one
log through one handle. Their `_with` forms,
[`read_at_with`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.read_at_with)
and [`write_at_with`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.write_at_with),
are `preadv2(2)` and `pwritev2(2)`: several buffers in one call, and a set of
[`RwFlags`](https://docs.rs/worldports/0.3.0/worldports/struct.RwFlags.html) that applies to this
call only.

| Flag | Kernel name | Taken by | What it does |
|---|---|---|---|
| `NOWAIT` | `RWF_NOWAIT` | reads only | answers `Ok(None)` instead of waiting for data not in the page cache |
| `DSYNC` | `RWF_DSYNC` | writes only | answers once the written data is durable: a durability point for that write |
| `ATOMIC` | `RWF_ATOMIC` | writes only | the write lands whole or not at all across a crash; its length must be within the file's untorn-write unit |

Each call refuses the flags it does not take, with `InvalidInput`. *What goes wrong without the
refusal:* `NOWAIT` on a write would turn "the write had to wait" into an error the caller cannot
tell from a real failure, and `RWF_APPEND` would write at the end of the file rather than at the
offset the caller named.

**Why a per-call flag, and not the file's.** The waiting rule ([02](02-waiting.md)) says a plain
call never blocks: "nothing yet" is `Ok(None)`. For a socket the kernel's `MSG_DONTWAIT` does
that per call. For a regular file the file-wide flag, `O_NONBLOCK`, does nothing at all, so the
per-call `RWF_NOWAIT` is the only way to ask "is it in memory?" without waiting. The plain
`read_at` stays a plain `pread`, which may wait for the device: it is the call a program makes
where waiting is acceptable (at startup, on a worker thread).

On tmpfs, whose files live only in memory, a `NOWAIT` read answers `Unsupported`: the filesystem
offers no non-blocking reads. On a block filesystem a read that misses the cache answers
`Ok(None)`. The repository's own test writes 64 KiB, drops it from the page cache, reads
`Ok(None)` with `NOWAIT`, then `Some(4096)` once a plain read has brought the range in.

### 3c. `statx`: what the file and its device allow

[`Fs::statx`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.statx) is
`statx(2)` on an open descriptor. It takes a
[`StatxMask`](https://docs.rs/worldports/0.3.0/worldports/struct.StatxMask.html) saying which
fields to fetch, and answers a [`Statx`](https://docs.rs/worldports/0.3.0/worldports/struct.Statx.html),
a plain record whose own `mask` says which fields the answer holds. Two families of fields matter
to a storage layer.

- **Direct I/O.** `O_DIRECT` skips the page cache: the device reads and writes the program's
  buffer itself. It refuses a buffer or an offset that is not aligned. `StatxMask::DIOALIGN`
  fetches `dio_mem_align` (the buffer address's alignment) and `dio_offset_align` (the offset's
  and length's); `dio_mem_align == 0` means the file takes no direct I/O.
- **Untorn writes.** A **torn write** is one that a crash leaves half old and half new. Some
  devices and filesystems promise that a write of the right size lands whole.
  `StatxMask::WRITE_ATOMIC` fetches `atomic_write_unit_min` and `atomic_write_unit_max`; a
  `RwFlags::ATOMIC` write must fit between them.

**A clear mask bit means "not reported", not "zero".** A field the filesystem does not report is
zero in the record, and its bit is clear in `mask`. *What goes wrong without reading the mask:* a
program that read `dio_offset_align == 0` as "any alignment" would issue direct I/O the device
refuses. The same rule covers the times: `atime`, `mtime`, `ctime` and `btime` are
[`WallTime`](https://docs.rs/worldports/0.3.0/worldports/struct.WallTime.html) values (calendar
time, see [03](03-time.md)), and a time outside `WallTime`'s range (before 1677 or after 2262)
leaves its bit clear rather than wrapping.

### 3d. The durability calls

| Call | System call | Durability point? |
|---|---|---|
| [`sync_all(&file_or_dir)`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.sync_all) | `fsync(2)` | yes: data and all metadata; on a directory, its entries |
| [`sync_data(&file)`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.sync_data) | `fdatasync(2)` | yes: the data, and the metadata needed to read it |
| `write_at_with(.., RwFlags::DSYNC)` | `pwritev2(2)` with `RWF_DSYNC` | yes, for the bytes of that write |
| a ring `fsync` ([06](06-ring.md)) | `IORING_OP_FSYNC` | yes, once its completion arrives |
| [`sync_file_range`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.sync_file_range) | `sync_file_range(2)` | **no**: it starts or waits for writeback and sends no flush |

`sync_file_range` exists for one job: writing a cold file's data back early, so that a later
`fsync` on a hot log does not queue behind it. Treating it as durable is the classic mistake the
table guards against.

Two more calls make a publish safe.
[`rename_at`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.rename_at) is
`renameat2(2)`: with [`RenameFlags::NOREPLACE`](https://docs.rs/worldports/0.3.0/worldports/struct.RenameFlags.html)
it refuses to replace an existing name (`AlreadyExists`), so two writers cannot silently overwrite
each other's file. [`set_times`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.set_times)
sets a file's or a directory's times (`utimensat(2)` on the open descriptor).

[`fallocate`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.fallocate) with
[`FallocateFlags::WRITE_ZEROES`](https://docs.rs/worldports/0.3.0/worldports/struct.FallocateFlags.html)
writes zeros to the device across a range, so a later write there changes no metadata and its sync
needs no journal commit: a log can prefill its next segment off the hot path.

### 3e. `Reach`: a claim of "simulated" that names its maker

[`Reach`](https://docs.rs/worldports/0.3.0/worldports/struct.Reach.html) is either `Reach::REAL`
or a claim of "simulated" made by one type, `unsafe { Reach::simulated_by::<P>() }`. Inside, a
claim holds the `TypeId` of `P`. Every files part answers one from its required
[`Fs::reach`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#tymethod.reach), and
[`reaches_real_device(&w)`](https://docs.rs/worldports/0.3.0/worldports/fn.reaches_real_device.html)
reads it:

```text
reaches_real_device(&w)  =  !w.fs().reach().is_simulated_by::<W::Fs>()
```

The claim counts only when the files part that answered it is the type it names. So:

- **A claim cannot be forged by copying.** A part that returns another part's claim in safe code
  (`fn reach(&self) -> Reach { SimDisk.reach() }`) answers a claim naming `SimDisk`, not itself,
  and the read answers **real**: the safe direction.
- **Making a claim is `unsafe`.** Its `# Safety` section is the promise "no call made through `P`
  reaches a real device's cache". A wrapper over a simulated part writes its own one-line claim.
- **`Host`'s files inherit their kernel's answer.** Every
  [`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html) (the seam of
  one method per system call beneath `Host`, see [01](01-worlds.md)) states a `REACH` constant.
  `StdFs<K>` answers its own claim exactly when `K` claims simulated, and a kernel that claims
  simulated must also refuse every real `std::fs` call (`RawCall::StdFile`), so nothing it serves
  reaches a disk.

```rust
use worldports::{Reach, prelude::*, reaches_real_device};
use worldports_host::{Host, Kernel, RawCall, SiteObserver};

/// A simulator's kernel: it reaches no device, so it admits no real call.
#[derive(Clone, Copy, Debug, Default)]
struct SimKernel;
impl SiteObserver for SimKernel {}
// SAFETY: `admits_real` refuses every call before it is made.
unsafe impl Kernel for SimKernel {
    // SAFETY: no call through `SimKernel` runs, so none reaches a device.
    const REACH: Reach = unsafe { Reach::simulated_by::<Self>() };
    fn admits_real(&self, _: RawCall) -> bool {
        false
    }
}

/// A real kernel that copies the simulator's claim in safe code.
#[derive(Clone, Copy, Debug, Default)]
struct Copying;
impl SiteObserver for Copying {}
// SAFETY: every call is the real one.
unsafe impl Kernel for Copying {
    const REACH: Reach = SimKernel::REACH;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
}

assert!(reaches_real_device(&Host));
let sim = Host::with_kernel(SimKernel);
assert!(!reaches_real_device(&sim));
let refused = sim.fs().read_to_string("/proc/self/stat").unwrap_err();
assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported); // and it touched no file
assert!(reaches_real_device(&Host::with_kernel(Copying)), "a copied claim answers real");
```

Notice that the copying kernel compiles and runs: nothing stops it, but its copied claim names
`SimKernel`, so the read sees through it.

### 3f. The device floor's refusals

worldports assumes Linux 7.0 on the host. A BlueField DPU's Arm cores run the vendor's stock
kernel, 6.8, which lacks two storage features: untorn writes (`RWF_ATOMIC`, Linux 6.11) and
`FALLOC_FL_WRITE_ZEROES` (Linux 6.17). A world started with
[`Host::checked_on(DeviceFloor::BLUEFIELD)`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html#method.checked_on)
compares each such call against its floor before making it, and answers `Unsupported` carrying a
[`BelowFloor`](https://docs.rs/worldports/0.3.0/worldports/struct.BelowFloor.html), which names
the [`KernelFeature`](https://docs.rs/worldports/0.3.0/worldports/enum.KernelFeature.html) and the
floor. *What goes wrong without it:* the old kernel would reject the unknown flag with a bare
error code, indistinguishable from a misaligned write, and the program could not tell "this device
cannot" from "I asked wrongly". [08](08-heterogeneous.md) covers device floors in full.

```rust
use std::io::IoSlice;

use worldports::{BelowFloor, DeviceFloor, FallocateFlags, KernelFeature, OpenOptions, RwFlags, prelude::*};
use worldports_host::{DeviceLinux, Host};

// On the DPU a program writes `Host::checked_on(DeviceFloor::BLUEFIELD)?`, which also checks the
// running kernel; `with_kernel` shows the same refusals on any machine.
let w = Host::with_kernel(DeviceLinux::on(DeviceFloor::BLUEFIELD));
let path = std::env::temp_dir().join(format!("guide-floor-{}", std::process::id()));
let f = w.fs().open(&path, OpenOptions::new().read(true).write(true).create(true))?;

let e = w.fs().write_at_with(&f, &[IoSlice::new(&[0; 4096])], 0, RwFlags::ATOMIC).unwrap_err();
assert_eq!(BelowFloor::of(&e).map(|b| b.feature), Some(KernelFeature::AtomicWrite));
assert_eq!(e.to_string(), "AtomicWrite needs Linux 6.11; this device's floor is 6.8");

let e = w.fs().fallocate(&f, FallocateFlags::WRITE_ZEROES, 0, 4096).unwrap_err();
assert_eq!(BelowFloor::of(&e).map(|b| b.feature), Some(KernelFeature::WriteZeroes));

// A plain write needs nothing newer, and is made.
assert_eq!(w.fs().write_at_with(&f, &[IoSlice::new(b"5912.25")], 0, RwFlags::empty())?, 7);
w.fs().remove_file(&path)?;
# Ok::<(), std::io::Error>(())
```

Notice that `BelowFloor::of` is how a program tells the floor's refusal from any other
`Unsupported`, and that the refusal comes before the system call, so the device sees nothing.

-----

## 4. Usage

**Positional writes and reads, with flags.** A log written at explicit offsets, one record made
durable by its own write, and a read that must not wait for the device.

```rust
use std::io::{ErrorKind, IoSlice, IoSliceMut};

use worldports::{OpenOptions, RwFlags, prelude::*};
use worldports_host::Host;

let fs = Host.fs();
let path = std::env::temp_dir().join(format!("guide-log-{}", std::process::id()));
let log = fs.open(&path, OpenOptions::new().read(true).write(true).create(true))?;

fs.write_at(&log, b"SPX 5912.25\n", 0)?; // in the page cache: not yet durable
let n = fs.write_at_with(&log, &[IoSlice::new(b"SPX 5913.00\n")], 12, RwFlags::DSYNC)?;
assert_eq!(n, 12); // answered once these 12 bytes are durable

let mut first = [0u8; 12];
assert_eq!(fs.read_at(&log, &mut first, 0)?, 12);
assert_eq!(&first, b"SPX 5912.25\n");

let mut second = [0u8; 12];
match fs.read_at_with(&log, &mut [IoSliceMut::new(&mut second)], 12, RwFlags::NOWAIT) {
    Ok(Some(n)) => assert_eq!(&second[..n], b"SPX 5913.00\n"), // in the page cache
    Ok(None) => {}                                             // it would have waited
    Err(e) => assert_eq!(e.kind(), ErrorKind::Unsupported),    // tmpfs: no non-blocking reads
}

let refused = fs.write_at_with(&log, &[IoSlice::new(b"x")], 0, RwFlags::NOWAIT).unwrap_err();
assert_eq!(refused.kind(), ErrorKind::InvalidInput); // a write takes only DSYNC and ATOMIC
fs.remove_file(&path)?;
# Ok::<(), std::io::Error>(())
```

Notice that a `NOWAIT` read has three answers, and a program handles each: the bytes; `None`
(read later, or on a thread that may wait); or `Unsupported` on a filesystem without the feature.
The temporary directory is tmpfs on many machines, so there the third answer is the one this
example meets.

**A durable publish.** The closing level written under a temporary name, made durable, renamed
into place without overwriting, and the directory synced.

```rust
use std::io::ErrorKind;

use worldports::{OpenOptions, RenameFlags, UnlinkFlags, prelude::*};
use worldports_host::Host;

let fs = Host.fs();
let base = std::env::temp_dir().join(format!("guide-publish-{}", std::process::id()));
fs.create_dir_all(&base)?;
let dir = fs.open_dir(&base)?;

let tmp = fs.open_at(&dir, "spx.close.tmp", OpenOptions::new().write(true).create(true).truncate(true))?;
fs.write_at(&tmp, b"5912.25", 0)?;
fs.sync_data(&tmp)?; // 1. the bytes
fs.rename_at(&dir, "spx.close.tmp", &dir, "spx.close", RenameFlags::NOREPLACE)?; // 2. the name
fs.sync_all(&dir)?; // 3. the directory

// A second publish under the same name is refused, and both files stay.
fs.write(base.join("spx.close.tmp"), "5913.00")?;
let e = fs.rename_at(&dir, "spx.close.tmp", &dir, "spx.close", RenameFlags::NOREPLACE).unwrap_err();
assert_eq!(e.kind(), ErrorKind::AlreadyExists);
assert_eq!(fs.read_to_string(base.join("spx.close"))?, "5912.25");

for name in ["spx.close", "spx.close.tmp"] {
    fs.unlink_at(&dir, name, UnlinkFlags::empty())?;
}
fs.remove_dir(&base)?;
# Ok::<(), std::io::Error>(())
```

Notice the order, which section 2a's crash timeline explains: after step 1 only the temporary
file is safe; after step 2 the new name may or may not survive; after step 3 it does. In a
simulated world each step is a point a test can fail, and the code that handles the failure
finally runs.

**Reading the storage facts.** A storage layer decides at open whether it can use direct I/O and
untorn writes. The decision is a pure function of a `Statx`, so a test builds one by hand, as a
simulator would, and the same function runs on the real file.

```rust
use worldports::{OpenOptions, Statx, StatxMask, prelude::*};
use worldports_host::Host;

/// How a log may write: `Some(alignment)` for direct I/O, and whether a 4 KiB record lands whole.
fn plan(s: &Statx) -> (Option<u32>, bool) {
    let direct = (s.mask.contains(StatxMask::DIOALIGN) && s.dio_mem_align != 0)
        .then(|| s.dio_mem_align.max(s.dio_offset_align));
    let untorn = s.mask.contains(StatxMask::WRITE_ATOMIC)
        && (s.atomic_write_unit_min..=s.atomic_write_unit_max).contains(&4096);
    (direct, untorn)
}

// What a file on an NVMe drive might report, built as a simulator builds one.
let nvme = Statx {
    mask: StatxMask::DIOALIGN | StatxMask::WRITE_ATOMIC,
    dio_mem_align: 4,
    dio_offset_align: 512,
    atomic_write_unit_min: 512,
    atomic_write_unit_max: 16384,
    ..Statx::default()
};
assert_eq!(plan(&nvme), (Some(512), true));
assert_eq!(plan(&Statx::default()), (None, false), "nothing reported: neither");

// The same function on a real file.
let fs = Host.fs();
let path = std::env::temp_dir().join(format!("guide-statx-{}", std::process::id()));
let f = fs.open(&path, OpenOptions::new().read(true).write(true).create(true))?;
let s = fs.statx(&f, StatxMask::DIOALIGN | StatxMask::WRITE_ATOMIC | StatxMask::SIZE)?;
if let (Some(align), _) = plan(&s) {
    assert!(align.is_power_of_two());
}
fs.remove_file(&path)?;
# Ok::<(), std::io::Error>(())
```

Notice that `plan` reads the mask before any field, so a field the filesystem left unreported is
never taken as a real zero.

-----

## 5. Guarantees and limits

**worldports promises:**

- Every `Fs` call on `Host` is the `std::fs` function or the one system call it names, inlined;
  `StdFs` is zero-sized over the real kernel.
- A positional call refuses the flags it does not take (`InvalidInput`), and a `NOWAIT` read
  answers `Ok(None)` rather than wait.
- Every storage call on `Host` (positional I/O, `statx`, `fallocate`, `renameat2`, the `ioctl`
  reads, `set_times`, `sync_file_range`) goes through its `Kernel`, so a faulting kernel reaches
  it under `Host`'s own logic. The syncs (`sync_all`, `sync_data`), `set_len`, `fstat`,
  `fstatfs`, the locks, extended attributes, file handles and the whole-file and path calls
  (`read`, `write`, `rename`, `create_dir_all`, …) do not: a kernel sees them only as
  `RawCall::StdFile`, through `admits_real` (section 2b), and can refuse them only as
  `Unsupported`. To answer `EIO` from a sync, replace the part (chapter [11](11-calls.md),
  section 4).
- `reaches_real_device` answers real unless the files part itself made an `unsafe` claim of
  "simulated"; a copied claim answers real.
- On a device floor, a call that needs a newer kernel answers `Unsupported` with `BelowFloor`
  before any system call.

**It does not promise:**

- That a plain `read_at` or a sync never waits. A file read is not a wait in the sense of
  chapter [02](02-waiting.md) (it depends on no other party), so the plain call is `pread`, and a
  cache miss waits for the device; a sync waits for the flush. Use `NOWAIT` where waiting is not
  allowed, and make syncs where a stall is acceptable (a worker thread, or the ring).
- Durability from anything but the calls in section 3d's table. `write_at` and
  `sync_file_range` are not durability points.
- That `statx` reports a fact: a filesystem may leave any field unreported. Read the mask.
- That an `unsafe` claim is true. `Reach::simulated_by` is a promise the compiler cannot check; a
  wrong one is its implementor's bug.
- Anything about a file reached around the world (a C library's own `open`).
  [`Fs::real_path`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html#method.real_path)
  answers the path such code should use, or `None` when the world's file has no real path.

-----

## 6. Checklist

- Every file call in the library goes through `w.fs()`, none through `std::fs` (the world-lint
  list in [12](12-staying-in-the-world.md) catches the rest).
- Each "this is saved" claim rests on a durability point from section 3d, never on `write_at`
  or `sync_file_range` alone.
- A publish is: file sync, `rename_at` (with `NOREPLACE` if overwriting is a bug), then a
  directory `sync_all`.
- A read on a path that must not stall uses `RwFlags::NOWAIT`, and handles `None` and
  `Unsupported`.
- Direct-I/O and untorn-write decisions read `Statx::mask` before any field.
- A fact of a real device is kept by `reaches_real_device(&w)`: in a process static when
  real, in the world's cells otherwise.
- Code that may run on a device's own cores checks `BelowFloor::of(&e)` and takes its
  fallback.

-----

## 7. Further reading

- docs.rs: [`Fs`](https://docs.rs/worldports/0.3.0/worldports/trait.Fs.html),
  [`RwFlags`](https://docs.rs/worldports/0.3.0/worldports/struct.RwFlags.html),
  [`Statx`](https://docs.rs/worldports/0.3.0/worldports/struct.Statx.html),
  [`Reach`](https://docs.rs/worldports/0.3.0/worldports/struct.Reach.html),
  [`reaches_real_device`](https://docs.rs/worldports/0.3.0/worldports/fn.reaches_real_device.html),
  [`BelowFloor`](https://docs.rs/worldports/0.3.0/worldports/struct.BelowFloor.html),
  [`StdFs`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.StdFs.html),
  [`DeviceLinux`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.DeviceLinux.html).
- In this guide: [02 The waiting rule](02-waiting.md) for the waiting rule;
  [11 Labelled calls](11-calls.md), section 4, for faulting the sync of a publish; [03 Time](03-time.md) for
  `WallTime`; [14 Cells](14-cells.md) for keeping a value per world; [06 The ring](06-ring.md)
  for a write and its `fsync` in one submit, and NVMe passthrough;
  [08 Heterogeneous hosts](08-heterogeneous.md) for device floors.
- Man pages: [`open(2)`](https://man7.org/linux/man-pages/man2/open.2.html),
  [`preadv2(2)`](https://man7.org/linux/man-pages/man2/preadv2.2.html) (`RWF_NOWAIT`, `RWF_DSYNC`,
  `RWF_ATOMIC`), [`statx(2)`](https://man7.org/linux/man-pages/man2/statx.2.html),
  [`fsync(2)`](https://man7.org/linux/man-pages/man2/fsync.2.html),
  [`sync_file_range(2)`](https://man7.org/linux/man-pages/man2/sync_file_range.2.html),
  [`rename(2)`](https://man7.org/linux/man-pages/man2/rename.2.html) (`RENAME_NOREPLACE`),
  [`utimensat(2)`](https://man7.org/linux/man-pages/man2/utimensat.2.html),
  [`fallocate(2)`](https://man7.org/linux/man-pages/man2/fallocate.2.html).
