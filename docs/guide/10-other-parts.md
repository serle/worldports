# Endpoints, stores, shared memory, loading and the environment: the remaining doors

This chapter covers the parts of a world that the other chapters lean on without teaching. Two are
the program's own: `Endpoint`, a request/response service the program calls, declared by a `Port`;
and `Store`, a keyed data store, declared by a `Table`. Three are the operating system's: `Shm`,
named shared-memory regions; `Loader`, the dynamic linker; and `Env`, the process's arguments and
environment variables. For each, the chapter says what it covers, why a world names it, and the
way to use it that keeps a program testable. It also answers two questions a first reader of
chapter [01](01-worlds.md) asks: why the smallest world must name `Endpoint` and `Store`, and why
their calls return futures when worldports is otherwise synchronous.

-----

## 1. The problem

Some terms first.

| Term | Meaning |
|---|---|
| **service** | another program the code talks to over the network: an options pricing service, a reference-data service |
| **data store** | a service that keeps rows by key: a database, a key-value store |
| **client** | the code in this program that speaks a service's protocol: it connects, sends a request, reads the reply |
| **future** | a Rust value that represents work not yet finished; an **executor** (tokio, say) *polls* it until it is ready, and `.await` is how async code waits on one |
| **shared memory** | memory mapped into two or more processes at once, so a write by one is a read by the other with no copy and no system call |
| **dynamic linker** | the part of the C library that loads shared libraries (`.so` files) into a running process and finds the address of each named function or variable, a **symbol** |
| **soname** | a library's name as the linker looks it up: `libc.so.6`, `libcuda.so.1` |
| **environment variable** | a `NAME=value` string a process is started with, inherited by its children |

Each of these doors fails a test in its own way.

- **The service is not there in the test.** A pricing function that asks the pricing service for
  an SPX quote cannot run in a unit test without the service, and with a real service the answer
  changes from run to run. The usual escape is a mock per call site, and every library mocks
  differently (the problem of chapter [01](01-worlds.md), section 1).
- **The shared-memory name is already taken.** A test that creates `/spx-book` fails with
  `EEXIST` when an earlier run crashed before removing it, or when two tests run at once.
- **The vendor library is on one machine only.** Code that loads a GPU runtime runs only where the
  runtime is installed, and loading it runs the library's own start-up code: a test of the
  "no GPU here" path, or of "the driver is too old", cannot be made on a developer's laptop.
- **The environment is global and shared.** Setting a variable in a test (`std::env::set_var`)
  changes it for every thread of the process, which is why Rust 2024 makes the call `unsafe`; two
  tests that set `SPX_FEED_DIR` at once see each other's values.

-----

## 2. The idea

### 2a. The program declares its dependencies; the world hands out the client

worldports cannot know a program's services, so it lets the program declare each one once, as a
unit struct, and asks every world to hand out a client for it.

```text
   the program declares                       the world hands out
   ────────────────────                       ───────────────────
   struct Pricing;                            w.endpoint(Pricing, addr)
   impl Port for Pricing {                         │
       NAME = "pricing"                            ▼
       Req  = QuoteRequest                    W::Endpoint<Pricing>
       Resp = Quote                                │
       Live<W> = PricingClient<W>  ──┐             │  .call(req)  → a future of Result<Quote, CallError>
       connect(w, addr)              │             ▼
   }                                 │        Host, parts!:  Live(PricingClient built in w)
                                     │                       its sockets are w's
   struct PricingClient<W>  ─────────┘        a simulator:   the same client over a simulated net,
   impl LiveEndpoint<Pricing>                                or an answer from its own model
```

A `Table` and a `Store` are the same shape for a keyed data store: `w.store(Positions, url)`
hands out `W::Store<Positions>`, with `get`, `put`, `delete` and `scan`.

The client is built **in the world** (`Port::connect(w, addr)` receives `w`), so a client that
opens its connection with `w.net()` and times out with `w.clock()` runs on whatever network and
clock the world has. In a `parts!` world with a `ManualClock`, its timeouts follow the manual
clock; in a simulator, its packets cross the simulated network.

### 2b. Shared memory: a name, or a descriptor

```text
   PageSize::Base                                 PageSize::Huge2M / Huge1G
   ──────────────                                 ─────────────────────────
   shm_open("/spx-book", O_CREAT | O_EXCL)        memfd_create(MFD_HUGETLB | size)
   a file in /dev/shm, found by name              anonymous: no name another process opens
          │                                              │
   ftruncate, mmap(MAP_SHARED)                    ftruncate, mmap(MAP_SHARED)
          │                                              │
   peer: shm.open("spx-book")                     peer: receives the descriptor
          │                                       (over a Unix socket, or inherited)
   shm.unlink("spx-book"): the name goes,
   the mappings stay until each is dropped
```

A region is reached by a name only on base pages. A huge-page region is shared by handing its
descriptor to the peer, which is why a `Region` crosses to the network and processes parts.

### 2c. The loader: tokens and addresses

```text
   unsafe { loader.open(c"libcuda.so.1", LoadFlags::standard()) }
          │   runs the library's initialisers, now, on this thread
          ▼
   Library  (a token: Copy, never closed, stamped with the loader's Issuer)
          │
   loader.symbol(lib, c"cuDriverGetVersion")
          ▼
   Option<NonNull<c_void>>   an address with no type
          │
   unsafe { transmute::<_, extern "C" fn(*mut c_int) -> c_int>(addr) }
          ▼
   a call into the library, at the type its header declares
```

A world's loader answers tokens and addresses. A test's loader may answer the address of a
function of its own for a symbol, and the program, which only casts and calls, cannot tell.

-----

## 3. How worldports does it

### 3a. `Port` and `Endpoint`

[`Port`](https://docs.rs/worldports/0.3.0/worldports/trait.Port.html) declares one network
dependency: a `NAME` (its key in a test's description of the world), the request and response
types (`Req`, `Resp`, each `Debug + Send`), and its production client `Live<W>`, built by
`connect(w, addr)`. The program writes that client by implementing
[`LiveEndpoint<P>`](https://docs.rs/worldports/0.3.0/worldports/trait.LiveEndpoint.html), once per
port.

A world hands out [`Endpoint<P>`](https://docs.rs/worldports/0.3.0/worldports/trait.Endpoint.html)
through [`World::endpoint(port, addr)`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.endpoint),
whose one call is [`call(req)`](https://docs.rs/worldports/0.3.0/worldports/trait.Endpoint.html#tymethod.call),
answering a [`CallError`](https://docs.rs/worldports/0.3.0/worldports/enum.CallError.html) on
failure: `Reset`, `Timeout`, or `Unavailable` with the client's own words. The error is text on
purpose: the live client's own error type is the program's, which the contract cannot name.

`Host`'s endpoint is [`Live`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Live.html)
around the program's client, built in `Host`; a `parts!` world's is the same, built in that
world. Each call is forwarded as it is.

**Which `Port` is which.** The word is used for three unrelated things in this guide and its API:

| Name | What it is |
|---|---|
| the trait `worldports::Port` | this section: one service the program depends on |
| [`RdmaPort`](https://docs.rs/worldports/0.3.0/worldports/struct.RdmaPort.html) | one port of an RDMA device, as `Net`'s device facts report it |
| a TCP or UDP port | the 16-bit number in a `SocketAddr` |

### 3b. `Table` and `Store`

[`Table`](https://docs.rs/worldports/0.3.0/worldports/trait.Table.html) declares one data
dependency: a `NAME`, a `Key` and a `Row`, and its client `Live<W>`, built by `connect(w, url)`
and written by the program as a [`LiveStore<T>`](https://docs.rs/worldports/0.3.0/worldports/trait.LiveStore.html).
[`World::store(table, url)`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.store)
hands out a [`Store<T>`](https://docs.rs/worldports/0.3.0/worldports/trait.Store.html):

| Call | Answers |
|---|---|
| [`get(&key)`](https://docs.rs/worldports/0.3.0/worldports/trait.Store.html#tymethod.get) | the row, or `None` |
| `put(key, row)` | `()`, once written |
| `delete(&key)` | `()`, once removed |
| `scan(&from, &to)` | the rows from `from` to `to`, in key order |

A failure is a [`StoreError`](https://docs.rs/worldports/0.3.0/worldports/enum.StoreError.html):
`Conflict` (a write lost a race with another writer), `Timeout`, or `Unavailable`.

### 3c. Why every world must name them

[`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html) has two generic
associated types, `type Endpoint<P: Port>` and `type Store<T: Table>`, and the methods
`endpoint` and `store`, none with a default. A world must therefore say what it hands out for
*every* port and table a program might declare, because code generic over `W: World` may call
`w.endpoint(Pricing, addr)` for any `Pricing`. A trait's associated type cannot have a default on
stable Rust, so even a world with no network names them.

The smallest world in chapter [01](01-worlds.md), section 3d, forwards both to `Host`'s:

```text
   type Endpoint<P: Port> = <Host as World>::Endpoint<P>;    fn endpoint(..) { Host.endpoint(port, addr) }
   type Store<T: Table>   = <Host as World>::Store<T>;       fn store(..)    { Host.store(table, url) }
```

That is the right default for a world that does not model the network, with one consequence to
know: the client is then built in `Host`, not in the test's world, so its sockets and timers are
the real ones. There are two other choices.

- **Build the client in the world itself**, `Live<P::Live<Self>>` as `parts!` does, so the
  world's own network and clock are the client's. `Live` is `worldports-host`'s.
- **Write your own endpoint and store**, for a world written on the contract alone (a simulator
  in its own workspace, which does not depend on `worldports-host`). The smallest is a type that
  reaches nothing: every call answers `Unavailable`.

```rust
use std::marker::PhantomData;

use worldports::{CallError, Endpoint, Port, Store, StoreError, Table};

/// A service or store this world does not reach: every call answers `Unavailable`.
pub struct Offline<T>(PhantomData<fn() -> T>);

impl<P: Port> Endpoint<P> for Offline<P> {
    async fn call(&self, req: P::Req) -> Result<P::Resp, CallError> {
        Err(CallError::Unavailable(format!("this world reaches no service ({req:?})")))
    }
}

impl<T: Table> Store<T> for Offline<T> {
    async fn get(&self, key: &T::Key) -> Result<Option<T::Row>, StoreError> {
        Err(StoreError::Unavailable(format!("this world keeps no store ({key:?})")))
    }
    async fn put(&self, key: T::Key, _row: T::Row) -> Result<(), StoreError> {
        Err(StoreError::Unavailable(format!("this world keeps no store ({key:?})")))
    }
    async fn delete(&self, key: &T::Key) -> Result<(), StoreError> {
        Err(StoreError::Unavailable(format!("this world keeps no store ({key:?})")))
    }
    async fn scan(&self, from: &T::Key, _to: &T::Key) -> Result<Vec<(T::Key, T::Row)>, StoreError> {
        Err(StoreError::Unavailable(format!("this world keeps no store ({from:?})")))
    }
}
```

The world then names it for both families:

```text
   type Endpoint<P: Port> = Offline<P>;    fn endpoint<P: Port>(&self, _: P, _: SocketAddr) -> Offline<P> { Offline(PhantomData) }
   type Store<T: Table>   = Offline<T>;    fn store<T: Table>(&self, _: T, _: &str) -> Offline<T>        { Offline(PhantomData) }
```

`PhantomData<fn() -> T>` makes `Offline<T>` `Send` and `Sync` whatever `T` is, which the traits
require, without storing a `T`. A simulator that models a service replaces the bodies with its
model: an in-memory table for a store, or a scripted answer per request for an endpoint. The
repository's own contract-only test world (chapter [17](17-conformance.md)) uses exactly this
shape.

### 3d. Why their calls return futures

Chapter [00](00-overview.md) says worldports is synchronous today, and every part this guide
teaches keeps that: a plain call answers at once, and a wait is a `_by(deadline)` form. Two
places in the contract return a future instead: `Clock::sleep_by_async` (chapter
[03](03-time.md)), and every call of `Endpoint`, `LiveEndpoint`, `Store` and `LiveStore`.

The reason for the second is in whose code runs. worldports does not implement any service's
protocol. An `Endpoint` on a real world forwards to the client the *program* wrote, and a program's
network client is usually async: an RPC or HTTP client, a database driver, running on the
program's executor. The traits were shaped for those clients when they were introduced (in 0.2,
beside `TokioClock`, a clock for programs on tokio), and 0.3 carried them over unchanged. So:

- worldports has no executor and never polls these futures. `Host`'s `Live` hands back the
  client's own future, and the program `.await`s it on whatever executor it runs.
- The waiting rule does not reach inside them. A deadline on a service call is the client's
  (its timeout, through `w.clock()`), answered as `CallError::Timeout`.
- The `Port` and `Table` docs say later forms, synchronous calls among them, will arrive as new
  traits, never as new required items on these.

A program with no async code can still use an endpoint: a future that is already finished when
first polled is ready at once (section 4's first example does exactly that).

### 3e. `Shm`

[`Shm`](https://docs.rs/worldports/0.3.0/worldports/trait.Shm.html) has three calls, and a world
owns the names they use.

- [`create(name, len, pages)`](https://docs.rs/worldports/0.3.0/worldports/trait.Shm.html#method.create)
  makes and maps a region. With [`PageSize::Base`](https://docs.rs/worldports/0.3.0/worldports/enum.PageSize.html)
  it is the POSIX region `name` (`shm_open` with `O_CREAT | O_EXCL`), refused with `EEXIST` when
  the name exists. With `Huge2M` or `Huge1G` it is an anonymous huge-page memfd: `name` only
  labels it in `/proc/<pid>/maps`, `open` cannot reach it, and an empty huge page pool answers
  `ENOMEM` (chapter [09](09-memory-random.md), section 2b).
- `open(name)` maps an existing base-page region, whole.
- `unlink(name)` removes the name; mappings already made stay valid until dropped.

The region, the world's [`ShmRegion`](https://docs.rs/worldports/0.3.0/worldports/trait.ShmRegion.html),
gives `as_ptr` and `len` like a `Mapping`, is unmapped when dropped, and its descriptor crosses to
the `Os`, `Fs`, `Net` and `Processes` parts: a peer receives it over a Unix socket or inherits it
as a child.

`Host`'s part is [`PosixShm`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.PosixShm.html);
a name without a leading `/` gets one. The world-safe habits:

- **Make names the run's own.** Put the process ID or a draw from `w.random()` in the name, so a
  crashed earlier run or a parallel test cannot collide with it.
- **Unlink as soon as the peer has opened it.** The name is only a rendezvous; once both sides
  have mapped the region, removing the name means a crash leaves nothing behind in `/dev/shm`.
- **Read and write through `as_ptr`**, as with any mapping: the other process writes the same
  bytes, so no Rust reference into the region may be held while it might (chapter
  [09](09-memory-random.md), section 3a).
- A simulated world cannot share a region with a real process: no `Host` part runs beside a
  simulated `Threads` (chapter [15](15-simulation.md)).

### 3f. `Loader`

[`Loader`](https://docs.rs/worldports/0.3.0/worldports/trait.Loader.html) is the dynamic linker:

| Call | Linux call | Answers |
|---|---|---|
| [`open(soname, flags)`](https://docs.rs/worldports/0.3.0/worldports/trait.Loader.html#method.open), `unsafe` | `dlopen` | a [`Library`](https://docs.rs/worldports/0.3.0/worldports/struct.Library.html) token, or a [`LoadFailure`](https://docs.rs/worldports/0.3.0/worldports/enum.LoadFailure.html): `Absent` or `NotLoaded`, with the linker's words |
| `open_set(members, flags)`, `unsafe` | `dlopen` of a list of the members | the set's token, with every member loaded into one scope, or a `LoadFailure` that names a member (below, *Library sets*) |
| `in_process(soname)` | `dlopen(RTLD_NOLOAD)` | the library if it is already loaded, loading nothing |
| `main_program()` | `dlopen(NULL)` | the program itself |
| [`symbol(lib, name)`](https://docs.rs/worldports/0.3.0/worldports/trait.Loader.html#method.symbol), `versioned_symbol`, `global_symbol` | `dlsym`, `dlvsym` | an address, or `None` |
| `object_of`, `object_at`, `link_map`, `file_of`, `mapped_file_at`, `symbol_at`, `is_undefined_at` | `dlinfo`, `dl_iterate_phdr`, `dladdr` | what the process has loaded, and what an address belongs to |

Three design choices, each with its reason.

- **`open` is `unsafe`.** Loading runs the library's initialisers at once, on this thread, and
  which file is loaded depends on `LD_LIBRARY_PATH` and the system's linker cache. Only the
  caller can promise the library is the one meant and is safe to start now; the `# Safety`
  section lists each promise. [`LoadFlags::standard()`](https://docs.rs/worldports/0.3.0/worldports/struct.LoadFlags.html#method.standard)
  is `NOW | LOCAL`.
- **A token is `Copy` and never closed.** A real `dlopen` is never undone, so a `Library` can sit
  in a per-world cache (`w.cached`, chapter [14](14-cells.md)) and every caller binds the library
  once.
- **A token carries its issuer.** Each loader stamps its tokens with an
  [`Issuer`](https://docs.rs/worldports/0.3.0/worldports/struct.Issuer.html); a loader given
  another world's token refuses it loudly instead of reading a handle that is not its own.

`Loader` is itself an `unsafe trait`: a program casts the addresses it answers to function types
and calls them, so an implementation promises each address is a real, live definition of that
name. A test double may answer the address of a function of its own, as long as it has the type
and ABI the library declares. Its nine coherence rules (one identity per object, the link map in
search order, …) are checked by
[`conformance::loader_coherence`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.loader_coherence.html),
and the ninth, about sets, by `conformance::loader_set_coherence`.

`Host`'s part is [`DlLoader`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.DlLoader.html).
It tells its kernel of every call, so a test counts each lookup and can refuse a load
(`loader.open`, as a file the linker could not open; chapter [11](11-calls.md), section 3e).
Its own records are kept without a lock, so a forked child binds symbols safely; the calls that
walk the link map take glibc's lock, which a fork does not reset, so a child forked from a
threaded parent should not call them (chapter [16](16-fork.md)).

#### Library sets

Three terms first. A shared library's **soname** is the name other files ask for it by
(`libcrypto.so.3`). A **`DT_NEEDED` record** is a line inside a library file that says "to use me,
load this soname too"; the dynamic linker reads them and loads each file named, and theirs, before
`dlopen` returns. A library's **scope** is the list of files the linker searches when the library
uses a name it does not define: the program and what it started with, then the file itself and
the files its records name. A library opened `LOCAL` is in nobody else's scope.

Some vendors leave records out. Their files are built for a program whose link line names all of
them, so each file uses the others' functions without saying where they are. SPDK's libraries are
the common example: `libspdk_nvme.so` uses dozens of symbols of `libspdk_env_dpdk.so` and of
OpenSSL and records neither. Such a file cannot be opened alone:

```text
   open("libspdk_nvme.so.17.0")
     -> NotLoaded: ".../libspdk_util.so.11.0: undefined symbol: spdk_realloc"
```

Opening the files one after another does not help either. Each was opened `LOCAL`, so none is in
the next one's scope, and where two files use each other no order exists at all. Opening them
`GLOBAL` works, and puts every name of every file, and of all their dependencies, where each
library loaded later finds it before its own.

A **library set** is the list of files that must be loaded together:

```rust,ignore
// SPDK's NVMe driver and its env layer, with two of the files they use and do not record.
let members = [c"libspdk_nvme.so.17.0", c"libspdk_env_dpdk.so.16.1", c"librte_eal.so.26", c"libcrypto.so.3"];
// SAFETY: the vendor builds these files to be linked into one program; their initialisers
// are sound on any thread, and they are called at the types their headers declare.
let set = unsafe { w.loader().open_set(&members, LoadFlags::standard()) }?;
let nvme = w.loader().in_process(members[0]).expect("a member of an open set is loaded");
let connect = w.loader().symbol(nvme, c"spdk_nvme_connect");
```

```text
   members: [N, E, R, C]                       the dynamic linker
        │                                           │
        ▼                                           ▼
   a list of the members  ───── opened once ────►  loads N, E, R, C and what each records,
   (nothing else in it)                            resolves each against all of them
        │
        └──► the set's token              in_process(N) ──► N's own token (nothing is loaded)
```

The linker treats the set as one library that needs every member, in the order listed. That gives
four rules, which are the linker's own and hold for every set:

1. **One object per soname.** A member some other code already loaded joins as the object it
   is, and a later `open` of a member answers the object the set loaded. So two crates that name
   one file, one in a set and one alone, share one copy, in either order. Two sets may share a
   member, and the other members of each do not see the other's.
2. **The scope is mutual.** A set reads as "these files see those", and the linker gives "these
   files all see each other". A member that was loaded before the set gains the set's list at
   the end of its own scope: whatever it looks up from then on (a `dlsym` from its own code, a
   function it bound lazily and has not called yet) can land in another member. The program
   outside the set still sees nothing.
3. **The first load wins.** A library's references are filled in when it is first loaded, and
   joining a set does not fill them in again. A library that loads alone and *behaves differently
   in company* (an optional, weak use of a name) keeps what it found alone. A library that
   cannot load alone is never in that position.
4. **The first member listed that defines a name wins,** for every member, including a later
   member that defines the name itself; and a member's definition is found before any member's
   own recorded dependency's. This is the rule of a linked program, one name and one winner,
   confined to the set. List only what is needed, and a family's own files before the files
   they borrow from.

A set that fails loads nothing. Its failure names a member where it can:

| The loader's text | Failure | `soname` |
|---|---|---|
| `libisal.so.2: cannot open shared object file: No such file or directory` | `Absent` | the member found nowhere |
| `.../libspdk_util.so.11.0: undefined symbol: crc16_t10dif_copy` | `NotLoaded` | the set's first member; the list is a file short |
| anything else, or a refusal of the call | `NotLoaded` (`Absent` for a refusal with `ENOENT`) | the set's first member |

There are no optional members at this level. A caller that can do without a member opens the set,
and on `Absent` naming that member opens it again without it: asking whether a file exists means
loading it, so trying with it first costs nothing.

**How `Host` opens one.** The linker makes a shared scope out of exactly one thing: the
dependency tree of a single `dlopen`. So `DlLoader` writes the bytes of a shared object whose only
content is one `DT_NEEDED` record per member (about 300 bytes and 17 a member, no code), puts
them in a memory file (`memfd_create`), seals it, and opens it by its path `/proc/self/fd/<n>`.
The set's own object is therefore in the link map, under that path: `object_of(set)` names it, and
a listing of the process's libraries should skip it.

What it costs, and the risks:

- **One descriptor per distinct list, for the rest of the process.** The linker knows a loaded
  object by its path, so the memory file's descriptor is never closed: a closed one would give
  its number to the next set, which the linker would then take for the first. The kernel is told
  of it as a resource kept (`Kernel::leak`), and a list asked for again is answered the set
  already open.
- **It needs `memfd_create` and `/proc`.** Where a system-call filter refuses the first or the
  second is not mounted, the set is `NotLoaded`, saying which. Nothing else is tried: a list
  object in a temporary file would need a writable directory, and could be swapped before the
  linker reads it.
- **It leans on glibc accepting a hand-written object.** Each part of it is standard ELF, and
  the object carries the notes that mark it fit for shadow stacks and branch tracking, since a
  process that enforces one refuses an object without its mark. A new protection would need its
  bit added before a process enforcing it could open a set; the failure is then the linker's own
  refusal, as `NotLoaded`. The form for 64-bit Arm is written and has not been loaded on one.
- **A debugger or a profiler that walks the link map** meets a name it cannot open from outside
  the process. The object holds no code, so no stack frame ever lands in it.
- **A wrong list fails when it is opened, not when it is compiled:** a file too few is an
  undefined symbol, a file too many is a file not installed.

In a test, a set is one call, `loader.open_set`, told once with its members
(`["libspdk_nvme.so.17.0", "libcrypto.so.3"], LoadFlags(NOW)`), so an observer can refuse a set
by a member it lists. A refusal is of the whole call, and answers for the set's first member.

### 3g. `Env`

[`Env`](https://docs.rs/worldports/0.3.0/worldports/trait.Env.html) is the process's start state,
read only: [`args_os`](https://docs.rs/worldports/0.3.0/worldports/trait.Env.html#tymethod.args_os),
[`var_os`](https://docs.rs/worldports/0.3.0/worldports/trait.Env.html#tymethod.var_os) and
`vars`, which an implementation writes; and `var` (UTF-8, `None` when not), `temp_dir`
(`TMPDIR`, else `/tmp`) and `current_dir`, which follow. `Host`'s part,
[`StdEnv`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.StdEnv.html), is
`std::env`, each call told to its kernel. [`NoEnv`](https://docs.rs/worldports/0.3.0/worldports/struct.NoEnv.html) has no
variables and no arguments, and `/` as its working directory. Chapter [01](01-worlds.md)'s first
usage example writes a test environment in fifteen lines.

There is no `set_var`. A variable a child needs is given to the child when it is spawned: a
[`Command`](https://docs.rs/worldports/0.3.0/worldports/struct.Command.html)'s
[`CommandEnv`](https://docs.rs/worldports/0.3.0/worldports/struct.CommandEnv.html) says whether
to start from the parent's variables or from none (`clear`), which to `set` and which to
`remove`, and with the `serde` feature it deserialises (from YAML, say, with a serde format
crate):

```yaml
env: { clear: true, set: { TZ: America/Chicago, SPX_FEED_DIR: /srv/spx } }
```

The starting variables are the world's: what its `Env` part answers to `vars()`. On `Host` that is
the process's own environment (`std::env`). In a `parts!` world whose `env` was replaced, `Host`'s
processes part starts a child from the replaced part's variables, because `parts!` hands that part
a clone of the world's `env`. So a test that replaces the environment controls what a child sees
as well as what the program reads; `clear: true` still gives a child exactly the variables named.

-----

## 4. Usage

**A service call, on the real world and in a test.** The program declares `Pricing`, writes its
client, and takes "something that answers `Pricing`" as a parameter, so a test can hand it a
double without writing a whole world.

```rust
use std::{
    future::Future,
    net::SocketAddr,
    pin::pin,
    task::{Context, Poll, Waker},
};

use worldports::{CallError, Endpoint, LiveEndpoint, Port, prelude::*};
use worldports_host::Host;

/// The SPX options pricing service.
struct Pricing;

#[derive(Debug)]
struct QuoteRequest {
    strike: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Quote {
    bid: u32,
    ask: u32,
}

/// The production client. A real one opens its connection through `self.w.net()`; this sketch
/// only reports that no service is listening.
struct PricingClient<W: World> {
    w: W,
    addr: SocketAddr,
}

impl<W: World> LiveEndpoint<Pricing> for PricingClient<W> {
    fn call(&self, req: QuoteRequest) -> impl Future<Output = Result<Quote, CallError>> + Send {
        let (addr, _net) = (self.addr, self.w.net());
        async move { Err(CallError::Unavailable(format!("nothing at {addr} for {req:?}"))) }
    }
}

impl Port for Pricing {
    const NAME: &'static str = "pricing";
    type Req = QuoteRequest;
    type Resp = Quote;
    type Live<W: World> = PricingClient<W>;
    fn connect<W: World>(w: &W, addr: SocketAddr) -> PricingClient<W> {
        PricingClient { w: w.clone(), addr }
    }
}

/// The program's code: the mid price of one strike.
async fn mid(pricing: &impl Endpoint<Pricing>, strike: u32) -> Result<u32, CallError> {
    let q = pricing.call(QuoteRequest { strike }).await?;
    Ok((q.bid + q.ask) / 2)
}

/// A test's double: one fixed quote, ready at once.
struct FixedQuote(Quote);

impl Endpoint<Pricing> for FixedQuote {
    fn call(&self, _: QuoteRequest) -> impl Future<Output = Result<Quote, CallError>> + Send {
        std::future::ready(Ok(self.0.clone()))
    }
}

/// Polls a future once: enough for one that never waits. A real program awaits on its executor.
fn ready_now<F: Future>(f: F) -> F::Output {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("this future waits: run it on an executor"),
    }
}

let addr: SocketAddr = "127.0.0.1:9300".parse().expect("an address");
let live = Host.endpoint(Pricing, addr);
assert!(matches!(ready_now(mid(&live, 4500)), Err(CallError::Unavailable(_))));
let double = FixedQuote(Quote { bid: 1210, ask: 1230 });
assert_eq!(ready_now(mid(&double, 4500)), Ok(1220));
```

Notice that `mid` never names a world, and that nothing in worldports polled the futures: the
caller did, here with a one-shot poll, in production with its own executor.

**A store with a table in memory.** `Positions` maps an SPX option's strike to a position; the
double is a `BTreeMap`, so `scan` comes back in key order as the trait requires.

```rust
use std::{
    collections::BTreeMap,
    future::{Future, ready},
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use worldports::{LiveStore, Store, StoreError, Table, World};

/// The desk's open positions, by strike.
struct Positions;

/// A production client would speak the database's protocol; this one is never connected here.
struct PositionsClient;

impl LiveStore<Positions> for PositionsClient {
    fn get(&self, _: &u32) -> impl Future<Output = Result<Option<i64>, StoreError>> + Send {
        ready(Err(StoreError::Unavailable("not connected".into())))
    }
    fn put(&self, _: u32, _: i64) -> impl Future<Output = Result<(), StoreError>> + Send {
        ready(Err(StoreError::Unavailable("not connected".into())))
    }
    fn delete(&self, _: &u32) -> impl Future<Output = Result<(), StoreError>> + Send {
        ready(Err(StoreError::Unavailable("not connected".into())))
    }
    fn scan(&self, _: &u32, _: &u32) -> impl Future<Output = Result<Vec<(u32, i64)>, StoreError>> + Send {
        ready(Err(StoreError::Unavailable("not connected".into())))
    }
}

impl Table for Positions {
    const NAME: &'static str = "positions";
    type Key = u32;
    type Row = i64;
    type Live<W: World> = PositionsClient;
    fn connect<W: World>(_: &W, _: &str) -> PositionsClient {
        PositionsClient
    }
}

/// A test's table, shared by every clone.
#[derive(Clone, Default)]
struct InMemory(Arc<Mutex<BTreeMap<u32, i64>>>);

impl Store<Positions> for InMemory {
    fn get(&self, key: &u32) -> impl Future<Output = Result<Option<i64>, StoreError>> + Send {
        ready(Ok(self.0.lock().expect("never poisoned").get(key).copied()))
    }
    fn put(&self, key: u32, row: i64) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.0.lock().expect("never poisoned").insert(key, row);
        ready(Ok(()))
    }
    fn delete(&self, key: &u32) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.0.lock().expect("never poisoned").remove(key);
        ready(Ok(()))
    }
    fn scan(&self, from: &u32, to: &u32) -> impl Future<Output = Result<Vec<(u32, i64)>, StoreError>> + Send {
        let rows = self.0.lock().expect("never poisoned").range(from..=to).map(|(k, v)| (*k, *v)).collect();
        ready(Ok(rows))
    }
}

/// The program's code: the net position between two strikes.
async fn net(positions: &impl Store<Positions>, from: u32, to: u32) -> Result<i64, StoreError> {
    Ok(positions.scan(&from, &to).await?.iter().map(|(_, n)| n).sum())
}

fn ready_now<F: Future>(f: F) -> F::Output {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("this future waits"),
    }
}

let table = InMemory::default();
for (strike, n) in [(4600, -5), (4400, 10), (4500, -3)] {
    ready_now(table.put(strike, n)).expect("an in-memory put");
}
assert_eq!(ready_now(net(&table, 4400, 4500)), Ok(7));
assert_eq!(ready_now(table.get(&4550)), Ok(None));
```

Notice that the double is written against `Store<Positions>`, the trait a world hands out, so the
program's code under test is the same code that runs against the real database.

**A shared region, created, opened by name, and unlinked.** One process plays both sides here;
the peer would run the same `open`.

```rust
use std::io;

use worldports::{PageSize, prelude::*};
use worldports_host::Host;

let w = Host;
let name = format!("spx-book-{}", w.os().getpid().as_raw()); // this run's own name
let region = w.shm().create(&name, 4096, PageSize::Base)?;
// SAFETY: offset 0 is inside the region, and nothing else writes it yet.
unsafe { region.as_ptr().cast::<u32>().write(4500) };
assert_eq!(w.shm().create(&name, 4096, PageSize::Base).unwrap_err().kind(), io::ErrorKind::AlreadyExists);

let peer = w.shm().open(&name)?;
w.shm().unlink(&name)?; // both sides have it: the name has done its job
// SAFETY: offset 0 is inside the peer's mapping, and the write above has finished.
assert_eq!(unsafe { peer.as_ptr().cast::<u32>().read() }, 4500);
assert_eq!(w.shm().open(&name).unwrap_err().kind(), io::ErrorKind::NotFound);

match w.shm().create(&name, 2 << 20, PageSize::Huge2M) {
    Ok(huge) => assert_eq!(huge.len(), 2 << 20),
    Err(e) => assert_eq!(e.raw_os_error(), Some(libc::ENOMEM)), // this host's 2 MiB pool is empty
}
# Ok::<(), io::Error>(())
```

Notice that the read through `peer` sees the write through `region` with no copy: they are two
mappings of the same pages. And the huge-page region needed no name: it would go to the peer as a
descriptor.

**A vendor library a test can replace.** The program loads the GPU runtime through `w.loader()`
and asks it for its driver version. A test loader answers the symbol with a function of its own,
so the code runs on a machine with no GPU, and the real library is never loaded.

```rust
use std::{
    ffi::{CStr, c_int, c_void},
    mem,
    ptr::NonNull,
};

use worldports::{Issuer, Library, LoadFailure, LoadFlags, LoadedObject, Scheduled, Threads, conformance, prelude::*};
use worldports_host::parts;

/// The program's code: the driver's version, or `None` with no runtime.
fn driver_version<W: World>(w: &W) -> Option<c_int> {
    // SAFETY: the GPU runtime is built to be loaded at run time, its initialisers are sound on
    // any thread, and its symbols are called at the types its header declares.
    let lib = unsafe { w.loader().open(c"libcuda.so.1", LoadFlags::standard()) }.ok()?;
    let f = w.loader().symbol(lib, c"cuDriverGetVersion")?;
    // SAFETY: the header declares `CUresult cuDriverGetVersion(int *version)`.
    let f: extern "C" fn(*mut c_int) -> c_int = unsafe { mem::transmute(f.as_ptr()) };
    let mut version = 0;
    (f(&mut version) == 0).then_some(version)
}

/// A test's stand-in for the runtime's one symbol.
extern "C" fn fake_version(out: *mut c_int) -> c_int {
    // SAFETY: the caller passes a valid, writable `int`, as the real function requires.
    unsafe { out.write(12_080) };
    0
}

/// A loader that "loads" only the GPU runtime, and answers its one symbol with `fake_version`.
#[derive(Clone)]
struct FakeRuntime {
    issuer: Issuer,
}

const RUNTIME: &CStr = c"libcuda.so.1";

// SAFETY: the one address answered is `fake_version`, a live function with the declared type
// and ABI; every other lookup answers `None`.
unsafe impl Loader for FakeRuntime {
    fn issuer(&self) -> Issuer {
        self.issuer
    }
    fn main_program(&self) -> Library {
        Library::new(0, self.issuer)
    }
    unsafe fn open(&self, soname: &CStr, _: LoadFlags) -> Result<Library, LoadFailure> {
        if soname == RUNTIME {
            return Ok(Library::new(1, self.issuer));
        }
        let reason = format!("{}: cannot open shared object file: not in this test", soname.to_string_lossy());
        Err(LoadFailure::Absent { soname: soname.into(), reason })
    }
    fn symbol(&self, lib: Library, name: &CStr) -> Option<NonNull<c_void>> {
        assert_eq!(lib.issuer(), self.issuer, "a token of another world");
        let f = fake_version as extern "C" fn(*mut c_int) -> c_int;
        (lib.raw() == 1 && name == c"cuDriverGetVersion").then(|| NonNull::new(f as *mut c_void)).flatten()
    }
    fn object_of(&self, lib: Library) -> LoadedObject {
        assert_eq!(lib.issuer(), self.issuer, "a token of another world");
        LoadedObject::new(lib.raw(), self.issuer, (lib.raw() == 1).then_some(RUNTIME))
    }
    fn is_undefined_at(&self, _: NonNull<c_void>) -> bool {
        false
    }
    fn link_map(&self) -> Vec<LoadedObject> {
        vec![self.object_of(self.main_program()), self.object_of(Library::new(1, self.issuer))]
    }
}

/// It never blocks, so any `Threads` schedules it.
impl<T: Threads> Scheduled<T> for FakeRuntime {}

let fake = FakeRuntime { issuer: Issuer::fresh() };
conformance::loader_coherence(&fake, None).expect("a coherent loader");
assert_eq!(driver_version(&parts! { loader: fake }), Some(12_080));
```

Notice the two `assert_eq!`s on the issuer and the `link_map` override: `loader_coherence`
hands the loader another world's token and expects a refusal (rule 8), and a loader whose `open`
succeeds must list what it opened (rule 5). Leave out the assertion in `object_of` and the check
fails with ``Incoherence { rule: 8, what: "`object_of` answered a token of another world" }``.

-----

## 5. Guarantees and limits

- **worldports supplies no service clients.** `Endpoint` and `Store` are the program's own clients
  behind a contract; worldports neither speaks a protocol nor polls a future.
- **The futures are the client's.** Their timeouts, retries and cancellation are the client's;
  the waiting rule (chapter [02](02-waiting.md)) governs only the world's own parts.
- **`parts!` cannot replace an endpoint or a store.** It builds the program's client in the
  `parts!` world; a test that answers a service itself passes a double to code written over
  `impl Endpoint<P>` (section 4), or writes a world.
- **Huge-page regions have no name.** `Shm::open` reaches base-page regions only; a huge-page
  region is shared by descriptor.
- **Loading is never undone.** A `Library` is never closed, and the library's termination code
  runs at the process's exit.
- **A child's environment starts from the world's `Env`.** On `Host` that is the process's own;
  in a `parts!` world with a replaced `env`, the replaced one. A `Processes` part you write
  yourself decides its own starting variables; the contract's `CommandEnv` says "the world's".

-----

## 6. Checklist

- Is each service and data store declared once, as a `Port` or `Table`, with its client built in
  the world it is given?
- Is the code that calls a service written over `impl Endpoint<P>` or `impl Store<T>`, so a test
  can hand it a double?
- Does each service client take its timeouts from `w.clock()` and its sockets from `w.net()`?
- Does each shared-memory name carry this run's own identity, and is it unlinked once the peer
  has opened it?
- Is every `loader.open` behind a `// SAFETY:` comment that says why the library is safe to start
  now, and is each symbol cast to the type its header declares?
- Is a loaded `Library` kept in a per-world cache, so it is bound once?
- Does the program read its configuration through `w.env()`, never `std::env`, and give children
  their variables through `CommandEnv`?

-----

## 7. Further reading

- [`Port`](https://docs.rs/worldports/0.3.0/worldports/trait.Port.html),
  [`Endpoint`](https://docs.rs/worldports/0.3.0/worldports/trait.Endpoint.html),
  [`Table`](https://docs.rs/worldports/0.3.0/worldports/trait.Table.html),
  [`Store`](https://docs.rs/worldports/0.3.0/worldports/trait.Store.html), and `Host`'s
  [`Live`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.Live.html).
- [`Shm`](https://docs.rs/worldports/0.3.0/worldports/trait.Shm.html) and
  [`PosixShm`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.PosixShm.html);
  [`Loader`](https://docs.rs/worldports/0.3.0/worldports/trait.Loader.html), its `# Safety` and
  coherence rules, and [`DlLoader`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.DlLoader.html);
  [`Env`](https://docs.rs/worldports/0.3.0/worldports/trait.Env.html) and
  [`CommandEnv`](https://docs.rs/worldports/0.3.0/worldports/struct.CommandEnv.html).
- In this guide: [01 Worlds and their parts](01-worlds.md) for the smallest world;
  [14 Cells](14-cells.md) for keeping a `Library` per world; [07 Processes and signals](07-processes-signals.md) for spawning children
  and passing descriptors; [08 Heterogeneous hosts](08-heterogeneous.md) for vendor libraries;
  [09 Memory and randomness](09-memory-random.md) for mappings and huge pages.
- Man pages: [`shm_open(3)`](https://man7.org/linux/man-pages/man3/shm_open.3.html),
  [`shm_overview(7)`](https://man7.org/linux/man-pages/man7/shm_overview.7.html),
  [`dlopen(3)`](https://man7.org/linux/man-pages/man3/dlopen.3.html),
  [`dlsym(3)`](https://man7.org/linux/man-pages/man3/dlsym.3.html),
  [`ld.so(8)`](https://man7.org/linux/man-pages/man8/ld.so.8.html),
  [`environ(7)`](https://man7.org/linux/man-pages/man7/environ.7.html).
- The Rust 2024 edition guide on [why `set_var` is `unsafe`](https://doc.rust-lang.org/edition-guide/rust-2024/newly-unsafe-functions.html).
