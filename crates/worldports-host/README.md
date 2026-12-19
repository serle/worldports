# worldports-host

The reference implementation of the [worldports](https://github.com/serle/worldports/tree/main/crates/worldports) contract: `Host`, the
production world, whose parts are the real clock, system calls, files, network, threads,
randomness, child processes, signals, environment, shared memory and dynamic loader of a Linux
7.0+ machine, and the helpers a test uses to replace one of them.

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0. If you depend on it now, pin an exact
> commit (`rev = ".."` beside `git`).

Use it in place of calling `std` and `libc` directly: production makes the same calls, and a test
can stop the clock, fail one `fsync` or replace the files, in the same program.

**One implementation, which a simulator replaces.** A program is written against the contract,
`W: World`, and names this crate once: as the default of its root type, which production uses.
Nothing else in the program needs this crate. A test double, or a deterministic simulator that
answers every call from a model, is another `World`, and the program runs on it unchanged.

`Host` is zero-sized, and its parts are zero-sized. Most of its calls are the `std` call or the
system call itself, `#[inline]`: on `Host`, `w.fs().read(p)` is `std::fs::read(p)`, and
`w.os().mlock(&map, r)` is one `mlock(2)`. The calls that differ are listed in
[How `Host` differs from `std`](#how-host-differs-from-std).

`Host` is built for a heterogeneous-compute machine: beside the files and sockets, its parts read
interface and device facts (RDMA, ethtool, DCB, a NIC's PHC), drive an `io_uring` ring with NVMe
passthrough, read the CPU's features on x86-64 and AArch64, and wait on a vendor library's own
descriptors (`LibraryFd`). On a device's own processor, `Host::checked_on` runs it at the device's
kernel floor.

```text
   your program (W: World)
            |
   +--------v---------+    parts! { clock: .., fs: .. }: Host with the parts
   |  Host            |    a test names replaced; the rest stay Host's
   |  SystemClock     |
   |  LibcOs + Ring   |    a simulated world: another crate's World,
   |  StdFs  LibcNet  |    the program unchanged
   |  LibcThreads ... |
   +--------+---------+
            | Kernel: one method per system call, the seam a test faults
            v
      Linux 7.0+ and its devices
```

## The shortest complete program

**What it does:** a library that reads the last SPX (S&P 500 index) quote a feed handler wrote to
disk, and says how old it is; then a test that moves the clock by hand.
**Use this when:** your code reads the time, a file or an environment variable.

```rust,test_harness
use std::{io, path::PathBuf, time::Duration};

use worldports::{WallClockId, WallTime, prelude::*};
use worldports_host::Host;

/// Reads the last SPX quote the feed handler wrote, `<stamp> <bid> <ask>`.
#[derive(Default)]
pub struct QuoteReader<W: World = Host> {
    w: W,
}

impl QuoteReader {
    /// Returns a reader of the real feed directory.
    pub fn new() -> Self {
        Self::in_world(Host)
    }
}

impl<W: World> QuoteReader<W> {
    /// Returns a reader in world `w`.
    pub fn in_world(w: W) -> Self {
        Self { w }
    }

    fn path(&self) -> PathBuf {
        let dir = self.w.env().var("SPX_FEED_DIR").unwrap_or_else(|| "/var/feeds".to_owned());
        PathBuf::from(dir).join("spx.last")
    }

    /// Returns the last quote and its age by the wall clock.
    pub fn last(&self) -> io::Result<(String, Duration)> {
        let text = self.w.fs().read_to_string(self.path())?;
        let (stamp, quote) = text.trim_end().split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let at: WallTime = stamp.parse().map_err(|_| io::ErrorKind::InvalidData)?; // another process's wall time
        Ok((quote.to_owned(), self.w.os().clock_gettime(WallClockId::Realtime).saturating_since(at)))
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, path::PathBuf, time::Duration};

    use worldports::{Scheduled, WallClockId, prelude::*};
    use worldports_host::{Host, parts};

    use super::QuoteReader;

    /// The test's directory, removed when the test ends, passed or failed.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The test's environment: one variable.
    #[derive(Clone)]
    struct FeedDir(PathBuf);

    /// Its reads never block, so any `Threads` schedules it.
    impl<T: Threads> Scheduled<T> for FeedDir {}

    impl Env for FeedDir {
        fn args_os(&self) -> Vec<OsString> {
            Vec::new()
        }
        fn var_os(&self, key: &str) -> Option<OsString> {
            (key == "SPX_FEED_DIR").then(|| self.0.clone().into())
        }
        fn vars(&self) -> Vec<(OsString, OsString)> {
            vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
        }
    }

    #[test]
    fn a_quote_ages_by_the_wall_clock() -> std::io::Result<()> {
        let dir = TempDir(std::env::temp_dir().join(format!("spx-quotes-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0)?;
        let reader = QuoteReader::in_world(parts! { env: FeedDir(dir.0.clone()) });
        let stamp = Host.os().clock_gettime(WallClockId::Realtime) - Duration::from_secs(90);
        std::fs::write(dir.0.join("spx.last"), format!("{stamp} 6050.25 6050.50\n"))?;

        let (quote, age) = reader.last()?;
        assert_eq!(quote, "6050.25 6050.50");
        assert!((Duration::from_secs(90)..Duration::from_secs(95)).contains(&age), "{age:?}");
        Ok(())
    }
}
```


Production writes `QuoteReader::new()` and never names a world: `QuoteReader` means
`QuoteReader<Host>`. The test replaces the clock and the environment with `parts!`, and keeps
`Host`'s real files.

## Refusing an old kernel at startup

**What it does:** checks once, at startup, that the kernel is Linux 7.0 or later.
**Use this when:** you write a program's `main`.

```rust
use worldports_host::{Host, StartupError};

fn main() -> Result<(), StartupError> {
    let host = Host::checked()?; // refuses a kernel older than Linux 7.0, or an unseeded one
    // build the program's root in `host`: `QuoteReader::in_world(host)`
    let _ = host;
    Ok(())
}
```

`StartupError` says which check refused: `KernelTooOld` names the running kernel's release and
the version required; `RandomUnseeded` says the kernel's random generator is not yet seeded, so
every `random().fill` would fail until it is. The constant `Host` does not check.
A program that skips the check runs its calls directly; in debug builds, the use of any of
`Host`'s parts but its clock and environment on an older kernel panics, naming the skipped
check.

## Replacing a part in a test

**What it does:** builds the real world with some parts replaced.
**Use this when:** a test needs to control one door and keep the others real.

`parts!` takes `key: value` pairs, each key at most once, in any order:

| Key | Value | When left out |
|---|---|---|
| `clock` | a `Clock` | `SystemClock`, the real clock |
| `fs` | an `Fs` | `StdFs`: `std::fs`, and the storage calls through the kernel |
| `env` | an `Env` | `StdEnv`: `std::env` |
| `os` | an `Os` | `LibcOs`: the system calls |
| `shm` | a `Shm` | `PosixShm`: `shm_open` and memfds |
| `loader` | a `Loader` | `DlLoader`: `dlopen` and `dladdr`, and a set of libraries opened as one |
| `random` | a `Random` | `LibcRandom`: `getrandom` |
| `threads` | a `Threads`, which schedules every other part | `LibcThreads`: std's threads, with a futex mutex, condition variable and barrier, reading the world's clock |
| `sites` | a `SiteObserver`, told the program's labelled sites | `()`, which observes nothing |
| `cells` | a `Cells`, where `World::cached` keeps its values | `Cells::new()`: the world's own |

A value that is not the part it names is refused where it is written
(`` `{integer}` is not an environment part ``), and an unknown or repeated key is refused naming
the key. `parts! {}` is `Parts::host()` with cells of its own: a value a library caches per
world (`w.cached(&FACT, init)`) is computed again in each composed world, so a value made
through a replaced part (a test loader's token) never reaches `Host`'s; `cells: Cells::PROCESS`
shares `Host`'s. `parts!` writes a `Parts`
value, whose fields are public, so the full literal is the same thing; prefer `parts!`, which fills
in every part a later release adds.

```rust
use std::time::Duration;

use worldports::{Timestamp, prelude::*};
use worldports_host::{ManualClock, parts};

let clock = ManualClock::at("2026-12-09T14:30:00Z");
let w = parts! { clock: clock.clone() };
clock.advance(Duration::from_secs(90));
assert_eq!(w.clock().now(), Timestamp::ZERO + Duration::from_secs(90));
```

### A double's part beside `Host`'s

A part whose resources are not real descriptors (in-memory files, say) can sit beside `Host`'s
parts once its world knows what each side's resources are to the other: the double's resources
are `HostDescriptor::FOREIGN` to `Host`'s parts, and a call given one answers `EBADF`, as Linux
answers a descriptor it does not know; `Host`'s resources are the double's
`Descriptor::default()`, none of its own. `foreign_part!` writes those impls in one line:

```rust
use std::io;

use worldports::{AsDescriptor, Descriptors, Leak, LibraryFd};
use worldports_host::{LibcOs, foreign_part};

/// A test's files part, held in memory.
struct MemFs;
/// A file of `MemFs`.
struct MemFile(io::Cursor<Vec<u8>>);

impl Descriptors for MemFs {
    type Descriptor<'a> = Option<usize>; // `None`: not one of its own
    fn library_descriptor(_: &LibraryFd<'_>) -> Option<usize> {
        None
    }
}
impl Leak for MemFile {}

foreign_part! { part: MemFs, resources: [MemFile] }

let file = MemFile(io::Cursor::new(b"6050.25".to_vec()));
let fd = AsDescriptor::<LibcOs>::as_descriptor(&file).fd();
assert_eq!(fd.unwrap_err().raw_os_error(), Some(9)); // EBADF
# let _ = file.0;
```

## Faulting the system calls: a `Kernel`

**What it does:** keeps `Host`'s typed system calls and replaces the calls under them.
**Use this when:** a test needs "the second `munmap` fails with `ENOMEM`", and every real code
path above it.

`Host`'s system calls and shared memory are built on a `Kernel`: one method per system call,
each defaulting to the real call, so a wrapper overrides only what it changes. `Linux` is the
trait with nothing overridden, and the default. Each typed call tells its kernel it starts
(`enter`, with its catalogue entry, `os.munmap`) and how it ended (`leave`); an `Err` from `enter`
is the call's answer, and the call has no effect: a refused `munmap` gives the mapping back.

```rust
use std::{io, sync::{Arc, atomic::{AtomicU32, Ordering}}};

use worldports::{HandBackError, MapFlags, Prot, Reach, prelude::*};
use worldports_host::{Host, Kernel, RawCall, SiteObserver, TypedCall};

/// Refuses the second `os.munmap` with `ENOMEM`.
#[derive(Clone, Default)]
struct SecondUnmapFails(Arc<AtomicU32>);

impl SiteObserver for SecondUnmapFails {}
// SAFETY: every call is the real one; `enter` only refuses.
unsafe impl Kernel for SecondUnmapFails {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true // the real waits too
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        if call.entry() == "os.munmap" && self.0.fetch_add(1, Ordering::Relaxed) == 1 {
            return Err(io::Error::from_raw_os_error(libc::ENOMEM));
        }
        Ok(())
    }
}

let w = Host::with_kernel(SecondUnmapFails::default());
let map = w.os().mmap_anon(8192, Prot::READ | Prot::WRITE, MapFlags::PRIVATE)?;
let kept = w.os().munmap(map, 0..4096).map_err(|e| e.error)?.tail.expect("the second page");
let HandBackError { error, value } = w.os().munmap(kept, 0..4096).unwrap_err();
assert_eq!(error.raw_os_error(), Some(libc::ENOMEM)); // refused, with no effect:
assert_eq!(value.len(), 4096); // the page is given back, still mapped
# Ok::<(), io::Error>(())
```

- **In a composed world,** give the world and each part you build by hand the same kernel,
  `parts! { clock: c.clone(), os: LibcOs::with_kernel(c, k.clone()), kernel: k }`, and a fault
  declared on a labelled site reaches the kernel before the call it labels.
- **The waits are not kernel methods:** `futex_wait_by`, `poll`, `poll_by` and the spins ask the
  kernel's `admits_real` first, and wait for real only if it admits them; a kernel that models
  time refuses them (`Unsupported`, or a panic naming the call where the wait has no error), and
  its simulator overrides them in its own `Os`. `futex_wake`, the fork guard and `fork_worker_by` go
  to the system directly.
- **Workers** start only over a kernel a worker can rebuild from nothing (`Kernel::for_worker`,
  `Linux`); over any other, `fork_worker_by` answers `Unavailable`.
- **A forgotten override is the real call:** a wrapper that means to fake a call must override it.
  `RAW_CALLS` lists the methods each typed call, and each resource's release, may call, so a
  simulator's tests can check it overrides every one of the calls it models.
- **Implementing `Kernel` is `unsafe`:** `Host`'s parts trust an answer such as `mmap`'s address to
  build a mapping safe code then reads and unmaps, so an implementation promises Linux's answers
  where they are trusted (the trait's `# Safety`), among them that a `munmap` or `MAP_FIXED` `mmap`
  answering `Err` had no effect.
  Forwarding to `Linux`, and refusing with an `Err` instead of making the call, keeps the
  promise. A fault that happens after the effect (a crash model's lost answer) answers `Ok` and
  records the fault, or ends the process; it never answers `Err` after acting.
- **`Linux` is a typed system-call library** of its own: `Linux.memfd_create(..)`,
  `Linux.statx(..)`; the file calls no typed part makes (`fstatat`, `linkat`, `unlinkat`, …) are
  its own inherent methods. Over `Linux`, the hooks are empty and inlined, and compile to nothing.

## Keeping a test out of a part: `Sandbox`

A test that must not touch the files, or must never unmap, says so with a `Sandbox`: the real
kernel, which panics at each call it denies. The panic names the call, its arguments and the
program's line, and code that ignores an error or falls back on one cannot hide it.

```rust
use std::panic::catch_unwind;

use worldports::prelude::*;
use worldports_host::{Sandbox, parts};

let w = parts! { kernel: Sandbox::denying(&["fs", "os.munmap"]) };
assert!(w.os().page_size().get() >= 4096); // every other call is real
let denied = catch_unwind(|| w.fs().read_to_string("/etc/desk/limits.txt")).unwrap_err();
assert_eq!(denied.downcast_ref::<String>().unwrap(), "sandboxed: fs.read_to_string(/etc/desk/limits.txt)");
```

- **A name is a part (`"fs"`), one call (`"os.munmap"`), a library (`"ibverbs"`) or one of its
  calls (`"ibverbs.post_send"`).** A library's name is the word before the dot in the entries its
  `library_calls!` table declares, not its file and not its crate. Any other name is refused when
  the sandbox is made, with the names it accepts: a misspelt name cannot make a sandbox that
  denies nothing. A library is known by its table: the ones linked into the binary (worldports'
  feature `site_tables`), and the ones given to `Sandbox::denying_with(&[TABLE], &[..])`.
- **A name denies the calls told under it, not what other calls do underneath.** A composed call
  is its own entry (`os.eventfd_read_by` is made with `"os.eventfd_read"` denied), a part's own
  work for another part is told to nobody (`processes.spawn` reads the files and the environment
  with `"fs"` and `"env"` denied), every timed call reads the clock for its deadline with
  `"clock"` denied, and a raw call of the kernel's is no typed call. A library set is its own
  entry too: `"loader.open_set"` denies a set and every member with it, `"loader.open"` denies
  none, and a set's memory file is made with `"os"` denied.
- **A release is never stopped:** a resource's drop and a library's `run_always` are made though
  denied, and so is any call on a thread that is already unwinding, where a second panic would end
  the process.
- **It guards the parts made over it.** A part a test replaces through `parts!` is the test's own
  code. It is a testing aid and no security boundary: a direct `std::fs` call never reaches it.
- **To cope with a missing part, use a stand-in:** `parts! { net: NoNet }` answers `Unsupported`,
  for a program that must go on without the part.

## Moving time

`ManualClock::at(rfc3339)` starts a clock at an instant; `advance(d)` and `advance_to(t)` move it
forward and wake every `sleep_by` and `sleep_by_async` whose deadline has passed. Clones share one
timeline. It does not track threads: if a test advances while a worker has not yet reached its
next wait, the worker sees the new time when it gets there. A test that needs "advance, then wait
until every thread has parked" needs a clock that counts threads, which a simulator provides.

A thread a program starts goes through its world, `w.threads().spawn(name, f)`, and is joined
with a deadline, `w.threads().join_by(&mut h, deadline)`, answering `Ok(None)` at it. On `Host`
the thread is std's; its locks (`lock_by`, `condvar_wait_by`, `barrier_wait_by`) wait on a futex
word with a deadline read on the world's clock, and never poison.

With the `tokio` feature, `Host<TokioClock>` sleeps on tokio's timer, so tokio's paused time
moves it.

## Starting worker processes

`Host`'s workers come from a fork server, a process forked before `main` while the program has
one thread, so a worker starts safely from a program with many. The program's own crate (a
binary, a test harness) places its constructor once:

```rust
use std::time::Duration;

use worldports::{Processes, WorkerMain, WorkerRequest, WorkerStart, prelude::*};
use worldports_host::{Host, LibcProcesses};

worldports_host::enable_workers!();

/// Runs in the worker: prints the symbol it was given.
struct Quote;

impl WorkerMain<LibcProcesses> for Quote {
    type World = Host;
    fn main(_w: &Host, start: WorkerStart<LibcProcesses>) {
        println!("{} 6050.25", String::from_utf8_lossy(start.data()));
    }
}

let p = Host.processes();
let soon = Host.clock().now() + Duration::from_secs(5);
let (worker, pipes) = p.fork_worker_by::<Quote>(&WorkerRequest::new(b"SPX"), soon).expect("a worker").expect("in time");
let out = pipes.stdout.expect("a worker's output");
let (mut text, mut buf) = (Vec::new(), [0u8; 64]);
while let Some(n) = p.read_by(&out, &mut buf, soon)?.filter(|&n| n > 0) {
    text.extend_from_slice(&buf[..n]);
}
assert_eq!(text, b"SPX 6050.25\n");
p.wait_by(&worker, soon)?;
# Ok::<(), std::io::Error>(())
```

The worker runs `Quote::main` in a `Host` it builds fresh; no value of `Quote` is made, here or in
the worker. Without the constructor, `fork_worker_by` answers `WorkerError::Unavailable`. A worker
is a child like any other: `wait_by` reports how it ended, and dropping it kills and reaps it within
the request's `drop_within`. A worker's descriptors are found at the numbers its request gave
them.

The worker is forked from the server, which was forked before `main`, so it sees the program's
statics as they were at start-up: a `OnceLock` the program set after start-up is unset in the
worker. Pass what the worker needs in the request's bytes and descriptors.

## How `Host` differs from `std`

Most of `Host`'s calls are the `std` call or the system call itself. These differ:

- **`sleep_by_async` on `SystemClock`** has no `std` equivalent. The first async sleep that has to
  wait starts one thread for the whole process, `worldports-timer` (shown as `worldports-time` by
  `ps` and `top`, which cut thread names at 15 bytes), and every sleep is woken from it, so it works
  on any executor.
  - The thread does not survive `fork`: in a child process, a `sleep_by_async` that has to wait
    never ends, and one that registers while a parent thread held the timers' lock at the fork
    waits forever.
  - It is not tokio's timer, so tokio's paused time neither moves it nor waits for it; use
    `TokioClock` for that.
- **Deadlines of the system calls** (`futex_wait_by`, `poll_by`, a socket's `recv_by`, a child's
  `wait_by`) are read on the world's clock, and "nothing yet" is answered only once that clock
  has passed the deadline. `parts! { clock: ManualClock::at(t) }` builds `LibcOs::reading(clock)`:
  each wait sleeps in the kernel for the time left on that clock, in real time, then reads the
  clock again and waits again while the deadline is ahead. On a manual clock nothing moves, a
  wait is held until its event comes; a test that wants it to time out advances the clock from
  another thread. An advance is seen when the current sleep ends, not at once.
- **`read_dir`** reads the whole listing into a `Vec` up front, asks each entry for its type (one
  more `lstat` per entry on a file system that does not report types), and fails on the first
  entry it cannot read.
- **`metadata`** returns worldports' `Metadata` (length, kind and file id), not
  `std::fs::Metadata`.
- **`open`** takes worldports' `OpenOptions`, which carries a mode and custom flags as values
  where `std` uses extension traits; it opens what `std::fs::OpenOptions` opens.
- **`var`** returns `None` for a value that is not UTF-8, where `std::env::var` returns an error;
  `var_os` returns the value.
- **`threads().join_by`** waits with a deadline: on the done word the thread sets after its Rust
  thread-locals drop, then on the thread's pidfd, so std's `join` never blocks past it. A
  `JoinHandle` dropped while its thread runs detaches it and tells the kernel
  (`Leaked::Detached`). A thread name is at most 15 bytes, as the kernel keeps it.
- **A resource another world made** reads as `HostDescriptor::FOREIGN`, and a call given one
  answers `EBADF`; in `poll` its entry is marked `NVAL` and the call does not wait, as Linux
  answers a descriptor it does not know.
- **Every socket call** passes `MSG_DONTWAIT`, so a plain call on a blocking socket (a
  library's, borrowed as a `LibraryFd`) answers at once, and every send passes `MSG_NOSIGNAL`: a
  closed peer is `BrokenPipe`, never a `SIGPIPE`. A Unix connect to a full backlog answers
  `Ok(None)`, and its `_by` form tries again each millisecond until the deadline; a TCP connect
  by a deadline waits for the socket to be writable, looks once more at the deadline, then reads
  `SO_ERROR`.
- **`send_batch` and `recv_batch`** carry at most 32 messages a call, on the stack; the count
  they answer says how many went.
- **`resolve_by`** is glibc's `getaddrinfo_a` with no notification, waited for with
  `gai_suspend` until the deadline; the lookup's own status decides, never the wait's answer. At
  the deadline the lookup is cancelled; one glibc has already started finishes in its resolver
  thread, and a later `resolve_by` or `stats` frees it once its status says it has ended. No
  glibc thread runs this crate's code. In a child forked from a process that
  has looked a name up, `resolve_by` answers `Forked` rather than risk glibc's resolver lock.
- **The interface reads** (`rtnl_getlink`, `ethtool_*`, `dcb_get`) take the kernel's network
  configuration lock (RTNL), which a slow driver can hold for long: read them at startup, not on
  a hot path. Each opens a socket of its own, so none shares state with another thread.
- **`poll`** converts each entry to the kernel's `pollfd` on the stack, for up to 64 entries; a
  larger set makes one allocation per call.
- **The loader** answers only the library tokens it handed out (from `open`, `open_set`, `in_process` or
  `main_program`), and panics on any other before calling `dlsym`, where `dlsym` would read
  through a bad handle. Each lookup with a token walks the list of handles handed out, which
  takes no lock, so a forked child's lookups are safe whatever its parent's threads were doing.
  `open` tells a library found nowhere (`LoadFailure::Absent`) from one that failed to load
  (`NotLoaded`) by glibc's `dlerror()` text in the C locale: a program that calls
  `setlocale(LC_ALL, "")` under a translated locale gets `NotLoaded` for a missing file.
  `mapped_file_at` reads `/proc/self/maps` on each call.
- **After a plain `fork`** of a threaded program, the child finds `Host`'s own state usable: the
  kernel calls hold no lock or static, and the loader keeps its tokens without a lock. Four
  things are the child's to avoid: a `sleep_by_async` (no timer thread, and its heap's lock may be
  held), reading the environment if a parent thread was setting a variable (std's environment
  lock), a loader call that walks the link map if a parent thread was walking it (glibc's
  `dl_iterate_phdr` lock), and the first use of a once-per-process value another thread was
  computing at the fork (the kernel check, the default huge page size): call `Host::checked()`
  before starting threads.
- **`fork_worker_by`** asks the fork server for the worker; the worker's parent is the server, so
  its status is read from its pidfd's exit information (`PIDFD_GET_INFO`, Linux 6.15), not
  `waitid`, and its standard input is `/dev/null`. The deadline is checked before the request is
  sent; the request itself does not wait on it.
- **`spawn`** is `pidfd_spawn`; a command with a parent-death signal takes a written-out `clone`
  with `CLONE_PIDFD` that sets the signal before `execve`. So does every command while `SIGCHLD`
  is ignored: the kernel then reaps a child as it ends, and only `clone` itself can tell its PID. The child's variables start from the
  processes part's environment (`StdEnv` on `Host`; under `parts!`, the world's `env`), which the
  `PATH` search also reads, and a program not found is `NotFound` before anything runs.
- **`stdin`** reads the process's own standard input without blocking by its kind: a pipe is read
  with `RWF_NOWAIT`, a socket and a file as they are, and anything else (a terminal) through a
  non-blocking description of its own, so descriptor 0's flags stay as they were. That
  description stays non-blocking through the reader, but an alias of it (`as_fd()`, a
  duplicate) is a terminal or FIFO like any other and can be made blocking; a read through the
  reader then waits.
- **Linking `worldports-host`** adds no constructor of its own before `main` and registers no
  `pthread_atfork` handler of its own. The contract crate, which every `Host` binary links, has
  one constructor in `.init_array`: it maps the cells' fork-generation page and registers their
  `pthread_atfork` child handler, so a forked child keeps the forking thread's cells its own. So
  a release binary that uses `Host`'s files and system calls has that one entry beyond what `std`
  adds. The fork guard detects a fork through a page of its own, without handlers.
  `enable_workers!` adds the fork server's constructor, which registers childsafe's handlers
  before `main`; without it they are registered at the first use of a `ChildSafe` lock or of the
  fork generation.
- **In debug builds,** every accessor but `clock()` and `env()` (`fs()`, `os()`, `net()`,
  `processes()`, `signals()`, `shm()`, `random()`, `threads()`, `loader()`) checks the kernel
  (one `uname` at the first, cached) and panics on a kernel older than Linux 7.0. Release
  builds make no check.

## Guarantees

- **No plain call waits.** Every call on a descriptor passes the kernel a per-call no-wait flag
  (`MSG_DONTWAIT`, `RWF_NOWAIT`) or runs on a descriptor the world keeps non-blocking, so a
  blocking socket a library handed over never stalls the caller. Each `_by` form waits until its
  deadline on the world's clock, and answers `None` there.
- **Fork-safe handles.** `LibcPoller`, `LibcRing`, `LibcSubscription`, `LibcChild` and
  `LibcJoinHandle` answer `Forked` in a forked child, and their drop there leaves the parent's
  resource alone.
- **Conformance.** `Host` and `parts! {}` pass every case of `worldports::conformance`.

## Platform

Linux 7.0 or later, on `x86_64` or `aarch64`; any other target is a compile error. Every mainline
kernel feature up to 7.0 is assumed, and checked once at startup by `Host::checked`. On a
device's own processor, whose vendor kernel is older (a BlueField DPU's Arm cores, Linux 6.8),
`Host::checked_on(DeviceFloor::BLUEFIELD)` checks that floor instead, and each call that needs a
newer kernel answers `Unsupported` carrying `BelowFloor`, or takes its stated fallback. The
minimum supported Rust version is 1.100.

The kind check that keeps a listener or an eventfd non-blocking needs `/proc` for a descriptor
the world has not marked (an `as_fd()` view, or a descriptor of std's, named to `fcntl_setfl` or
an eventfd write): it reads `/proc/self/fdinfo`. A `LibcFd`, made or adopted, is marked once and
never reads it again. Without `/proc` (not mounted, or `openat` refused by a seccomp filter),
clearing `O_NONBLOCK` on an unmarked non-socket, and an eventfd write through an unmarked handle,
answer the `openat`'s error and change nothing.

## Roadmap

Async support is coming. What is here now is the sans-IO, caller-driven base (plain calls that never block,
`_by` deadlines, the epoll poller and the `io_uring` ring); an async face over the same worlds
comes in a later release.

## Links

API documentation: `cargo doc -p worldports-host --open` ·
[worldports](https://github.com/serle/worldports/tree/main/crates/worldports), the contract ·
[the guide](https://github.com/serle/worldports/blob/main/docs/guide/README.md) ·
[CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md)

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
