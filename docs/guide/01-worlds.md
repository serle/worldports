# Worlds and their parts: one value for every door

This chapter teaches what a world is made of and the four ways to get one: `Host`, the real
machine; `parts!`, the real machine with some parts replaced; the stand-ins, parts that refuse
every call; and a world you write yourself. It then goes one layer down, to the `Kernel` seam
under `Host`'s system calls, which lets a test fault a single call while every real code path
above it still runs, and says which calls that seam reaches. Chapter [00](00-overview.md)
introduced the idea; this one is the mechanics.

-----

## 1. The problem: one fake per library does not compose

Before worldports, the usual way to test code that reads the time is to give it a trait:

```text
   crate quotes                    crate retry
   trait QuoteClock { now() }      trait RetryClock { now(); sleep() }
        |                               |
        v                               v
   FakeQuoteClock (test)           SystemRetryClock (nobody replaced it)
```

Each library invents its own clock trait, slightly different from the next. A program that uses
both must wire two clocks, and a test that moves one has not moved the other. Consider a quote
handler whose test advances its fake clock by 30 seconds to trigger a reconnect, while the retry
library underneath it still reads the real clock: the backoff waits real seconds, the test passes
or fails depending on how loaded the CI machine is, and the failure cannot be replayed. The same
happens for files, environment variables and every system call, each with its own trait or none.

What is wanted is one value that carries every door, which every library takes, so that one test
controls all of them at once.

-----

## 2. The idea: a world is a bundle of parts

A **world** is a value of a type that implements [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html).
A **part** is one kind of door, with a trait of its own. The world names each part's type as an
**associated type** (a type a trait asks its implementor to name, such as `Iterator::Item`) and
hands the part out through an accessor.

```text
   World
   +--------------------------------------------------------------------------+
   |  accessor        associated type   trait        what it covers            |
   |  clock()      -> Self::Clock        Clock        time, sleeps, deadlines   |
   |  fs()         -> &Self::Fs          Fs           files and directories     |
   |  env()        -> &Self::Env         Env          environment variables     |
   |  os()         -> &Self::Os          Os           system calls, the ring    |
   |  net()        -> &Self::Net         Net          sockets, device facts     |
   |  threads()    -> &Self::Threads     Threads      threads, locks, atomics   |
   |  random()     -> &Self::Random      Random       randomness, seeded streams|
   |  processes()  -> &Self::Processes   Processes    children, pipes, workers  |
   |  signals()    -> &Self::Signals     Signals      signals as events         |
   |  shm()        -> &Self::Shm         Shm          named shared memory       |
   |  loader()     -> &Self::Loader      Loader       dlopen and symbols        |
   |                                                                          |
   |  and the world's own calls, beside the parts:                            |
   |  cached, cached_by, install    values made once per world   (chapter 14) |
   |  endpoint, store               the program's own services                |
   |                                and data stores       (10-other-parts.md)|
   |  at, enter_site, leave_site,   labelled calls a test can                 |
   |  reach_point                   fault or count             (11-calls.md) |
   |  check_kernel                  "is the kernel 7.0 or later?"             |
   +--------------------------------------------------------------------------+
```

The parts are what a program calls; the world's own calls are what a library or a test uses to
keep values per world, reach the program's own services, and label calls. `at` comes with every
world (`WorldExt`, which the prelude brings), and `check_kernel` has a default body. The others a
world must write, its five hooks included; section 3d shows the shortest way.

Three properties make the bundle work.

- **A part is its own handle.** Every part is `Clone + Send + Sync`. A part that keeps state (an
  in-memory file system) shares it behind an `Arc`, so a clone handed to a thread and the
  original see the same state. The clock is returned by value, `w.clock()`, so it can move into a
  thread; the others are returned by reference.
- **A part owns its resources.** A file is the files part's `File` type, a mapping is the system
  calls part's `Mapping` type. A resource crosses to another part only where the world's bounds
  say so: a file can be mapped by `os()`, a memfd (an anonymous file in memory) can be sized by
  `fs()`, any of them can be sent over a Unix socket. Code generic over `W: World` gets those
  crossings without bounds of its own.
- **Every part is scheduled by the world's threads.** Each associated type carries the bound
  `Scheduled<Self::Threads>`. It says the part can run beside that threads part. A part that
  blocks a thread inside the kernel cannot sit beside a simulator's threads, which must see every
  wait, and the compiler refuses that world. Chapters 13 and 15 explain why.

A world's resource types have aliases, so a struct names what it holds without spelling out the
part: [`FileOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.FileOf.html),
`MappingOf<W>`, `TcpOf<W>`, `ChildOf<W>`, `MutexOf<W, T>` and the rest.

There are four ways to get a world, from the most real to the least.

```text
   more real                                                        less real
   |                                                                        |
   Host              parts! { .. }            stand-ins (No*)       your own World
   every part is     Host's parts, with       a part that refuses   every part is
   the real          the ones a test names    every call            yours: a double,
   machine           replaced                 (Unsupported)         or a simulator
```

-----

## 3. How worldports does it

### 3a. `Host`: the real machine at no cost

[`Host`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html) is the production
world. It is zero-sized, and its value is a constant of the same name, so code reads
`QuoteReader::in_world(Host)`. Most of its calls are the `std` call or the system call itself,
`#[inline]`: on `Host`, `w.fs().read(p)` compiles to `std::fs::read(p)`. Its crate's README lists
the few calls that differ (a non-UTF-8 environment value reads as `None`, the locks never poison,
every wait has a deadline).

`Host` has two type parameters with defaults, `Host<C = SystemClock, K = Linux>`: `C` is the
clock it reads, a **process clock** (a clock with one instance for the whole process, which
`Host` reaches without storing it: the `ProcessClock` trait; chapter [03](03-time.md)), and `K` is the `Kernel` its system calls are made on
(section 3e).

A program's `main` calls [`Host::checked()`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html#method.checked)
once. It refuses a kernel older than Linux 7.0 and a random generator not yet seeded, with a
typed `StartupError`. *What goes wrong without it:* on a kernel older than 7.0 the program runs
its calls anyway, and the first call that needs a newer kernel fails as that kernel fails it, far
from startup. In debug builds there is a backstop: on a kernel older than 7.0, the first use of
any part but the clock and the environment panics, naming the skipped check. On a 7.0 kernel
nothing panics, which is why the examples in this guide can use the bare `Host` constant.

The first lines of a program's `main`:

```rust
use worldports::prelude::*;
use worldports_host::{Host, StartupError};

let w = Host::checked()?; // refuses an old kernel or an unseeded generator, with a typed error
let _pid = w.os().getpid();
# Ok::<(), StartupError>(())
```

### 3b. `parts!`: the real machine with some parts replaced

[`parts!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.parts.html) takes
`key: value` pairs, each key a part's accessor, and fills every part not named with `Host`'s. It
writes a [`Parts`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Parts.html)
value, a struct with one public field per part.

| Key | Value | When left out |
|---|---|---|
| `clock` | a `Clock` | `SystemClock`, the real clock |
| `fs` | an `Fs` | `StdFs`: `std::fs`, with the storage calls through the kernel |
| `env` | an `Env` | `StdEnv`: `std::env`, told to the kernel |
| `os` | an `Os` | `LibcOs`, reading its deadlines on the world's clock |
| `net` | a `Net` | `LibcNet`, reading the world's clock |
| `threads` | a `Threads` | `LibcThreads`, reading the world's clock |
| `processes`, `signals`, `shm`, `loader`, `random` | that part | `Host`'s |
| `kernel` | a `Kernel`, under every part you leave out, and told the library calls, labelled calls and points ([11](11-calls.md)) | `Linux`, the real kernel, which observes nothing |
| `cells` | a `Cells`, where per-world cached values live | the world's own |

Two details matter. First, the real parts left to `Host` read their deadlines on the clock you
named: `parts! { clock: ManualClock::at(t) }` builds an `os` part whose waits compare against the
manual clock (chapter [02](02-waiting.md) shows what that means for a real wait). Second, a `parts!` world keeps
its own cache of per-world values, so a value computed through a replaced part never leaks into
`Host`'s (chapter [14](14-cells.md)).

*What goes wrong without it:* the alternative is writing the `Parts` literal by hand, naming every
part. It compiles today and breaks the day a release adds a part. A value that is not the part it
names is refused where it is written: `parts! { env: 42 }` fails with
`` `{integer}` is not an environment part ``.

### 3c. Stand-ins: parts for a world that has none

A **stand-in** is a part for a world that does not have that kind of door. The contract ships one
per part: [`NoFs`](https://docs.rs/worldports/0.3.0/worldports/struct.NoFs.html), `NoEnv`,
[`NoOs`](https://docs.rs/worldports/0.3.0/worldports/struct.NoOs.html), `NoNet`, `NoShm`,
`NoLoader`, `NoRandom`, `NoProcesses`, `NoSignals` and
[`NoThreads`](https://docs.rs/worldports/0.3.0/worldports/struct.NoThreads.html).

- A call that can fail answers `ErrorKind::Unsupported`.
- A call that cannot fail answers empty: `NoEnv` has no variables, `NoOs` answers a machine of one
  process (IDs of 1, the user `nobody`, 4096-byte pages, no CPU features).
- Their resources are [`Never`](https://docs.rs/worldports/0.3.0/worldports/struct.Never.html), a
  type with no values, so every method on one is unreachable.
- `NoThreads` is a world of one thread: `spawn` is refused, and the locks still work, because one
  thread can always take a lock it does not hold.

The same "refuse by default" holds for every part trait: each call that can fail has a default
body answering `Unsupported`, so a test double implements only the calls its tests reach.

### 3d. Your own world

`World` is an open trait. A **test double** replaces one part; a **simulator** implements every
part and answers every call from a model. A world names its eleven parts as associated types and
hands them out. Beyond the parts, `World` asks for five items that a first world only forwards;
read them as boilerplate now, and their chapters later:

- `cached`, `cached_by` and `install` keep values made once per world (a parsed configuration,
  say), each in a static `WorldCell`. A world forwards them to a
  [`Cells`](https://docs.rs/worldports/0.3.0/worldports/struct.Cells.html), the table those
  values live in, which it owns: `Cells::new()` gives a world values of its own (chapter
  [14](14-cells.md)).
- `Endpoint<P>` and `Store<T>` name the program's own clients: an endpoint for each
  request/response service the program calls (a `Port` describes one), and a store for each keyed
  data store it keeps (a `Table` describes one); their calls are futures. A world with no model
  of its own forwards both to `Host`'s, as below; a world written on the contract alone, without
  `worldports-host`, names its own (chapter [10](10-other-parts.md), section 3c, shows the
  ten-line shape).

The smallest complete world is built from stand-ins and a manual clock:

```rust
use std::net::SocketAddr;

use worldports::{
    CallEnd, Cells, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, NoThreads, Port, Table, Timestamp, TypedCall, Verdict, WorldCell,
    prelude::*,
};
use worldports_host::{Host, ManualClock};

/// A world with a clock and nothing else: every other call is refused.
#[derive(Clone)]
struct OnlyTime {
    clock: ManualClock,
    cells: Cells, // its own values, never `Host`'s
}

impl World for OnlyTime {
    type Clock = ManualClock;
    type Fs = NoFs;
    type Env = NoEnv;
    type Os = NoOs;
    type Net = NoNet;
    type Processes = NoProcesses;
    type Signals = NoSignals;
    type Shm = NoShm;
    type Loader = NoLoader;
    type Random = NoRandom;
    type Threads = NoThreads;
    type Endpoint<P: Port> = <Host as World>::Endpoint<P>;
    type Store<T: Table> = <Host as World>::Store<T>;

    // The five hooks: this world hears nothing, and says so.
    fn enter_call(&self, _: &TypedCall<'_>) -> Verdict { Verdict::Run }
    fn leave_call(&self, _: &TypedCall<'_>, _: CallEnd<'_>) {}
    fn enter_site(&self, _: &'static str, _: &'static str) {}
    fn leave_site(&self) {}
    fn reach_point(&self, _: &'static str, _: Option<&mut dyn std::any::Any>) {}

    fn clock(&self) -> ManualClock { self.clock.clone() }
    fn fs(&self) -> &NoFs { &NoFs }
    fn env(&self) -> &NoEnv { &NoEnv }
    fn os(&self) -> &NoOs { &NoOs }
    fn net(&self) -> &NoNet { &NoNet }
    fn processes(&self) -> &NoProcesses { &NoProcesses }
    fn signals(&self) -> &NoSignals { &NoSignals }
    fn shm(&self) -> &NoShm { &NoShm }
    fn loader(&self) -> &NoLoader { &NoLoader }
    fn random(&self) -> &NoRandom { &NoRandom }
    fn threads(&self) -> &NoThreads { &NoThreads }
    fn endpoint<P: Port>(&self, port: P, addr: SocketAddr) -> Self::Endpoint<P> {
        Host.endpoint(port, addr)
    }
    fn store<T: Table>(&self, table: T, url: &str) -> Self::Store<T> {
        Host.store(table, url)
    }
    fn cached<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T> {
        self.cells.cached(self, cell, init)
    }
    fn cached_by<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T> {
        self.cells.cached_by(self, cell, deadline, init)
    }
    fn install<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, value: T) -> &'static T {
        self.cells.install(self, cell, value)
    }
}

let w = OnlyTime { clock: ManualClock::at("2026-12-11T14:30:00Z"), cells: Cells::new() };
assert_eq!(w.fs().read("/srv/spx.last").unwrap_err().kind(), std::io::ErrorKind::Unsupported);
assert_eq!(w.env().var("SPX_FEED_DIR"), None);
assert_eq!(w.os().getpid().as_raw(), 1); // one process, and nothing else
w.clock.advance(std::time::Duration::from_secs(5));
assert_eq!(w.clock().now().to_string(), "t+5s");
```

Notice that the world itself is plain data: the clock is a field, and the accessor clones it, so
every clone of the world shares one timeline. Notice too that its cells are its own. Had it
forwarded to `Cells::PROCESS`, the process's table that `Host` uses, a value computed under the
manual clock would be the value every other world sees (chapter [14](14-cells.md), section 1). A simulator is the same shape with real models in
place of the stand-ins. The repository's own tests include one: a whole world built from the
contract alone, with files, memfds and shared memory in memory and a simulated completion ring.
Chapter [17](17-conformance.md) shows how to check a world you write against the contract's conformance cases.

### 3e. The `Kernel` seam beneath `Host`

A world can be replaced at two levels.

```text
   level 1: replace the part          level 2: replace the system calls under Host's part

   w.os().munmap(map, range)          w.os().munmap(map, range)
        |                                  |
        v                                  v
   your Os impl: you write          LibcOs (Host's typed logic, kept):
   everything, checks included        range checks, whole pages, HandBackError
                                           |
                                           |  kernel.enter("os.munmap")   <- may refuse
                                           |  kernel.munmap(addr, len)    <- may be replaced
                                           |  kernel.leave("os.munmap", outcome)
                                           v
                                      Linux, or your wrapper around it
```

[`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html) is a trait in
`worldports-host` with one method per system call `Host`'s typed parts make, named after the call
(`mmap`, `munmap`, `memfd_create`, `statx`, …). Every method has a default: the real call.
[`Linux`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Linux.html) is the kernel
with nothing overridden, and `Host`'s default. A wrapper overrides only the calls it changes, and
[`Host::with_kernel(k)`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html#method.with_kernel)
builds `Host` over it. The seam exists for three jobs.

- **Fault injection with the real code paths.** "The second `munmap` fails with `ENOMEM`" is a
  few lines: `enter` refuses the call. `Host`'s own logic above it still runs, so the test checks
  the code the program will really execute. A refused `munmap` gives the mapping back, still
  mapped, through its [`HandBackError`](https://docs.rs/worldports/0.3.0/worldports/struct.HandBackError.html):
  an error that carries the value the refused call was given, so the caller keeps it rather than
  lose it. `enter` reaches the system-call part's typed calls, its waits on descriptors and rings included,
  and every call of the files part (the end of this section says what it does not reach). `RAW_CALLS`, below, names every
  call it reaches. [11](11-calls.md) shows faulting in full, and the tool for an answer that is no
  error.
- **Accounting.** Each typed call tells its kernel it starts, `enter`, with a
  [`TypedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.TypedCall.html) that
  holds its **catalogue entry** (`os.munmap`, the stable name of the typed call) and can describe
  its arguments, and how it ended, `leave`. A kernel
  that records them is a journal of every system call the program made, in order.
- **Refusing the real machine.** `admits_real(call: RawCall) -> bool` is the one method with no
  default. [`RawCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.RawCall.html)
  names each raw call (`MemfdCreate`, `Ppoll`, `StdFile` for `std::fs`'s calls, …). A simulator's
  kernel answers `false`, so a call it forgot to override answers `Unsupported` carrying a
  [`RefusedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.RefusedCall.html),
  instead of quietly reaching the real kernel. `RAW_CALLS` lists, for each catalogue entry, the
  raw calls it may make, so a simulator's tests can check it overrides every one.

**Why `Kernel` is an `unsafe trait`.** `Host`'s parts turn the kernel's answers into owned
resources that safe code then uses: `mmap` answering `Ok(p)` becomes a mapping that safe code
reads and later unmaps. A kernel that lied (answered an address it had not mapped) would make safe
code read wild memory. So an implementation promises to answer as Linux does wherever an answer is
trusted; the trait's `# Safety` section lists each promise. Two rules cover nearly every wrapper:

- forwarding to the real call, and refusing with an `Err` *instead of* making the call, keep every
  promise, because a refusal has no effect to trust;
- a fault that happens *after* the effect (a crash model's "the unmap happened, the answer was
  lost") must never answer `Err`, because the typed call would hand back a mapping that is gone
  and its drop would unmap the range again, perhaps someone else's by then. It answers `Ok` and
  records the fault, or ends the process as a crash would.

**Why every `Kernel` is also a `SiteObserver`.** A [`SiteObserver`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.SiteObserver.html)
is told when the program enters a labelled call (a call it named with `w.at(site)`) and when it
reaches a labelled point. `Kernel` requires it so that one value can both observe a site and fault
the calls made there; every method has a default that does nothing, which is why the examples
below write an empty `impl SiteObserver for X {}`. [11](11-calls.md) teaches labelled
calls.

**What the seam does not cover.** The waits are not kernel methods: each asks `admits_real` first
and then waits for real, and a simulator models them in its own `Os`. A wait on a descriptor or a
ring, such as `poll_by`, is announced all the same: once, however many times it looks. So is a
wait on a word: `futex_wait_by` (sleep until a **word**, a 32-bit value in memory that threads
share, changes from the value the caller saw; a futex is the kernel's call for that, chapter
[13](13-threads.md)), the spins (loops that re-read a word without sleeping until it changes or
a deadline passes), and the threads' locks, park and barrier. The page size, the CPU features and
`futex_wake` are announced and then go to the system directly; none can fail, so a kernel counts
them and cannot refuse them. A resource's drop is announced too, under its type's name
(`LibcMapping::drop`), as a call that is made whatever the kernel answers. Only the fork guard and
the workers are announced to nobody. `StdFs`'s whole-file and path calls, locks and
extended attributes announce themselves through `enter` like any other, and are then `std::fs`'s or
direct: a kernel has no method to override for them, and admits or refuses them as
`RawCall::StdFile`. The environment's calls (`RawCall::StdEnv`) and the loader's
(`RawCall::DynamicLinker`) are the same: announced, then made if the kernel admits them.

Every `Kernel` also states `REACH`, its claim of whether the calls it makes reach a real device;
the examples below claim real. Chapter [04](04-files.md), section 3e, teaches that claim.

-----

## 4. Usage

**The same function on two worlds.** A library reads where the SPX feed lives; a test gives it an
environment of one variable and keeps `Host`'s other parts.

```rust
use std::{collections::BTreeMap, ffi::OsString, sync::Arc};

use worldports::{Scheduled, Threads, prelude::*};
use worldports_host::{Host, parts};

fn feed_dir<W: World>(w: &W) -> String {
    w.env().var("SPX_FEED_DIR").unwrap_or_else(|| "/var/feeds".to_owned())
}

/// An environment a test fills, shared by every clone.
#[derive(Clone, Default)]
struct MapEnv(Arc<BTreeMap<String, String>>);

/// Its reads never block, so any `Threads` schedules it.
impl<T: Threads> Scheduled<T> for MapEnv {}

impl Env for MapEnv {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.0.get(key).map(OsString::from)
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.0.iter().map(|(k, v)| (k.into(), v.into())).collect()
    }
}

let env = MapEnv(Arc::new(BTreeMap::from([("SPX_FEED_DIR".into(), "/srv/spx".into())])));
assert_eq!(feed_dir(&parts! { env: env }), "/srv/spx");
let _real = feed_dir(&Host); // whatever this machine's environment says
```

Notice that `MapEnv` implements three methods and inherits the rest (`var`, `current_dir`,
`temp_dir`) from `Env`'s provided bodies, and that `feed_dir` never learns which world it ran in.

**A world with no network.** A stand-in removes a door, so a test proves the code under it never
touches the network.

```rust
use std::{io::ErrorKind, net::SocketAddr};

use worldports::{NoNet, prelude::*};
use worldports_host::parts;

let w = parts! { net: NoNet };
let addr: SocketAddr = "127.0.0.1:9100".parse().expect("an address");
assert_eq!(w.net().udp_bind(addr, &[]).unwrap_err().kind(), ErrorKind::Unsupported);
assert!(w.os().getpid().as_raw() > 0); // the system calls are still the real ones
```

Notice that the rest of the world is still `Host`'s: only the door named was replaced.

**Accounting: a journal of the system calls.** A kernel that records each catalogue entry, over
the real calls.

```rust
use std::{io, sync::{Arc, Mutex}};

use worldports::{MapFlags, MemfdFlags, Prot, Reach, prelude::*};
use worldports_host::{Host, Kernel, RawCall, SiteObserver, TypedCall};

/// Records every typed call's catalogue entry, and makes the real call.
#[derive(Clone, Default)]
struct Journal(Arc<Mutex<Vec<&'static str>>>);

impl SiteObserver for Journal {}
// SAFETY: every call is the real one; `enter` only records.
unsafe impl Kernel for Journal {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        self.0.lock().expect("never poisoned").push(call.entry());
        Ok(())
    }
}

/// Makes a 4 KiB order book in a memfd, mapped shared: on any world.
fn book<W: World>(w: &W) -> io::Result<usize> {
    let fd = w.os().memfd_create(c"book", MemfdFlags::CLOEXEC)?;
    w.fs().set_len(&fd, 4096)?;
    let map = w.os().mmap_file(&fd, 0, 4096, Prot::READ_WRITE, MapFlags::SHARED)?;
    Ok(map.len())
}

let journal = Journal::default();
assert_eq!(book(&Host::with_kernel(journal.clone()))?, 4096);
assert_eq!(
    *journal.0.lock().expect("never poisoned"),
    ["os.memfd_create", "fs.set_len", "os.mmap_file", "LibcMapping::drop", "LibcFd::drop"]
);
# Ok::<(), io::Error>(())
```

Notice that the journal holds the files part's `fs.set_len` between the two system calls: the
system-call part's typed calls and every call of the files part, a whole-file read such as
`w.fs().read(p)` included, announce themselves through `enter`. The last two entries are no calls
of the program's: `book` drops its mapping and then its descriptor as it returns, and each drop
announces itself under its type's name.

**A kernel that refuses every real call.** Any call the kernel does not make itself is refused
and named, rather than made. A simulator's kernel starts the same way, and would also claim
"simulated" in `REACH` (chapter [04](04-files.md), section 3e); this one makes no call, so its
claim does not matter here.

```rust
use std::io;

use worldports::{MemfdFlags, Reach, prelude::*};
use worldports_host::{Host, Kernel, RawCall, RefusedCall, SiteObserver};

#[derive(Clone)]
struct AdmitsNothing;

impl SiteObserver for AdmitsNothing {}
// SAFETY: it makes no call at all; every inherited call is refused before it runs.
unsafe impl Kernel for AdmitsNothing {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        false
    }
}

let w = Host::with_kernel(AdmitsNothing);
let e = w.os().memfd_create(c"book", MemfdFlags::CLOEXEC).unwrap_err();
assert_eq!(e.kind(), io::ErrorKind::Unsupported);
let refused = e.get_ref().and_then(|e| e.downcast_ref::<RefusedCall>()).map(|r| r.0);
assert_eq!(refused, Some(RawCall::MemfdCreate));
assert_eq!(e.to_string(), "the kernel does not admit the real `memfd_create`");
```

Notice that the error names the raw call, so a simulator's author learns which call to model next.

-----

## 5. Guarantees and limits

- **`Host` costs nothing.** `Host`, `StdFs`, `LibcOs`, `LibcNet` and the other host parts over
  `Linux` are zero-sized (checked by `const` assertions), and over `Linux` the kernel's hooks are
  empty, inlined, and compile to nothing.
- **Every trait is open.** Any crate may implement `World` or any part; the one sealed trait,
  `Discard`, marks the values a program may give up when a call is refused (a ring's claim, or a
  value carrying one; chapter [06](06-ring.md)).
- **The contract never names an implementation.** `worldports` has no item or doc that names
  `worldports-host`, so a simulator depends on the contract alone.
- **A forgotten override is the real call.** A wrapper kernel that answers `admits_real` with
  `true` and forgets to override a call makes the real one. Answer `false` for every call you do
  not mean to make.
- **Every call is announced; not every call is a `Kernel` method.** The waits, `futex_wake`, the
  once-per-process facts, `StdFs`'s whole-file calls, and the calls of the environment and the
  loader are announced, and then go to the system directly. The fork guard and the workers are
  not announced. A test that must control those replaces the part, not the kernel.
- **A stand-in refuses; it does not model.** `NoOs`'s waits on a word (`futex_wait_by`, the spins)
  answer at once from the word's current value, without sleeping: with one thread nobody else
  could change it. That is right only with one thread, so `NoOs` is scheduled by `NoThreads` alone.
  A simulator whose threads take turns gives its world `ScheduledOs`, the same stand-in with waits
  that block in the scheduler ([chapter 15](15-simulation.md)).

-----

## 6. Checklist

- Is your program's root generic over `W: World = Host`, with every library taking the same `w`?
- In a test, did you replace only the parts the test must control, with `parts!`?
- Does each part you wrote share its state behind an `Arc`, so clones agree?
- Does each part you wrote implement `Scheduled<T>` only for the threads parts it can run beside?
- To fault one system call with the real code paths, did you wrap `Linux` in a `Kernel` rather
  than replace the part?
- Does your faulting kernel refuse *before* the effect, and never answer `Err` after acting?
- Does a simulator's kernel answer `admits_real` with `false`, so a forgotten call is named?

-----

## 7. Further reading

- [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html), its associated types
  and the resource aliases.
- [`Host`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Host.html),
  [`parts!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.parts.html) and
  [`Parts`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Parts.html).
- [`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html), with its
  full `# Safety` list, [`RawCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.RawCall.html)
  and [`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html).
- [`Reach`](https://docs.rs/worldports/0.3.0/worldports/struct.Reach.html); the full story is in
  [04 Files](04-files.md).
- In this guide: [02 The waiting rule](02-waiting.md), which every part's calls follow;
  [13 Threads](13-threads.md) and [15 Simulation](15-simulation.md) for `Scheduled`;
  [14 Cells](14-cells.md) for `cached` and `Cells`; [17 Conformance](17-conformance.md) for
  checking a world you write.
- [`mmap(2)`](https://man7.org/linux/man-pages/man2/mmap.2.html) and
  [`memfd_create(2)`](https://man7.org/linux/man-pages/man2/memfd_create.2.html), the calls the
  examples make.
