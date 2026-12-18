# Cells: values made once per world

This chapter covers cells: how a library keeps a value it makes once (a resolved symbol, a
device's gate, an order book's static layout) and reads many times, through the world instead of
a `static OnceLock`. It covers the three calls (`cached`, `cached_by`, `install`), the choice
between a world's own cells and the process's, why `OnceLock` is the wrong tool in a world, and
how the cells survive a fork and a panicking initialiser. The fork itself, and the examples that
fork, are in chapter [16](16-fork.md).

-----

## 1. The problem

Some terms first.

- A **lazily initialised value** is made the first time someone asks for it, by an
  **initialiser** (`init`), and then handed out again and again. std's tools for it are
  `OnceLock` and `LazyLock`: a `static` that runs its initialiser once per process.
- A **world** (chapter [01](01-worlds.md)) is the value through which a program reaches
  everything outside its memory. One process can hold several: `Host`, and a test world built
  with `parts!` beside it.
- **Forking** copies a process. The child has a copy of the parent's memory but only the thread
  that called `fork` (chapter [16](16-fork.md)).

A `static OnceLock` breaks in a world in four ways.

**It leaks a value from one world into another.** A device library keeps its **gate** (its
record of which devices exist and which features they have, which every later call consults
before it touches a device) in a `static OnceLock<Gate>`, built by scanning the
machine through the world it was first called with. A test then builds a world with two
simulated devices and calls the library. The `OnceLock` is already full, from the earlier call
with `Host`, so the test silently gets the real machine's gate, and passes or fails for reasons
that have nothing to do with the code under test.

**Its wait has no deadline, and no world can see it.** A second thread that asks while the first
is still in `init` blocks inside std, with no deadline. Under a simulator (chapter
[15](15-simulation.md)) that is fatal. A simulator lets one thread run at a time, and the right
to run is called the **token**; if the blocked thread holds the token, the thread in
`init` never gets to finish, and the run stops.

**It does not survive a fork.** If another thread is inside the initialiser when the process
forks, the child's copy of the `OnceLock` says "being initialised" forever: the thread that
would finish it does not exist in the child. The child's first look waits for good.

**A re-entrant initialiser deadlocks.** An initialiser that, through some chain of calls, asks
for its own cell waits for itself. std documents the outcome as unspecified, and today it
deadlocks.

-----

## 2. The idea

**A cell's value lives in a world, and the cell is only a key.** A library declares a
[`WorldCell<T>`](https://docs.rs/worldports/0.3.0/worldports/struct.WorldCell.html) static, and reads it only through a world: `w.cached(&CELL, init)`. The world
decides where the value is kept:

```text
  static BOOK: WorldCell<OrderBook>            the key, and the process's own slot
  ┌────────────────────────────────┐
  │ slot: state word | value ptr   │◄──────── Cells::PROCESS: the static's slot itself
  └────────────────────────────────┘          (Host, and any world that names it)
              │ address = key
              ▼
  Cells::new() store, one per world             a world's own cells
  ┌──────────────────────────────────────────┐
  │ 256 buckets ─► entry(key, type) ─► slot  │   (parts! {} by default)
  │                                    state word | value ptr
  └──────────────────────────────────────────┘
```

Each slot is two words and no lock: a **state word** and a **value pointer**. The state word is
in one of three states:

```text
                 look claims it (compare-exchange)
     EMPTY ──────────────────────────────────────► RUNNING(generation)
       ▲                                              │       │
       │ init panicked: the guard empties it          │       │ init returned:
       └──────────────────────────────────────────────┘       │ publish the value,
                                                              ▼ then mark
     any state ── install: publish, then mark ──────────► DONE (final)
```

`RUNNING` carries the process's **fork generation**, a number that changes in every forked
child; section 3e explains why. The value pointer is null until the value is **published** by one
compare-exchange from null, and it never changes after that.

A look reads the value pointer first, so the common case is one load:

```text
  w.cached(&CELL, init)
     │
     ├─ value pointer set?                         ──► the value (no scheduling point)
     ├─ state DONE?                                ──► the value
     ├─ RUNNING in this generation:
     │     ├─ by this very thread (inside its own init) ──► panic, naming the type
     │     ├─ cached:    ──► None at once ("another thread is making it")
     │     └─ cached_by: ──► count itself as a waiter, then sleep on the state word (the
     │                       world's futex) to the deadline, then look again; None only once
     │                       the deadline has passed
     └─ EMPTY, or RUNNING from an older generation:
           claim it (EMPTY → RUNNING(now)), run init, publish, mark DONE,
           and wake the sleepers if any thread is counted as waiting
```

**The wake is made only when a thread waits.** Beside the state word the slot keeps a count of
the threads that may be asleep on it. A `cached_by` that finds the cell being made adds itself
to the count, reads the word once more, and sleeps only if it still says `RUNNING`; when the
sleep ends it takes itself off. Whoever moves the word off `RUNNING` (the end of `init`, the
guard of a panicking `init`, an `install`) reads the count after the move, and calls the world's
`futex_wake` only if it is not zero. So the ordinary case, a cell one thread makes while nobody
waits, tells the world no wake at all.

```text
   the waiter (cached_by)                 the thread that ends init
   ──────────────────────                 ─────────────────────────
   1. count += 1                          a. word: RUNNING → DONE
   2. read the word again                 b. read the count
   3. still RUNNING? sleep on it          c. not zero? futex_wake
```

*Why a wake is never lost:* steps 1, 2, a and b are ordered one after another in a single order
all threads agree on. If the waiter's read (2) comes before the move (a), then its add (1) came
before the count was read (b), so the wake is made, and the futex itself refuses to sleep on a
word that has already moved. If the read (2) comes after the move, the waiter sees `DONE` and
does not sleep. A forked child inherits the count as it stood, which may be too high; that costs
one wake and loses none.

An analogy: a numbered locker per world. The locker's door tag says "empty", "being filled by
someone" or "full". You read the tag, never wait without a watch, and a tag dated before the
building was copied (the fork) means nobody is coming back to fill it.

-----

## 3. How worldports does it

### 3a. The three calls

| Call | Answers | Waits |
|---|---|---|
| [`World::cached`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.cached)`(&cell, init)` | the value, running `init` if the cell is empty; `None` only while another thread of the process is in `init` for this cell in this world | never |
| [`World::cached_by`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.cached_by)`(&cell, deadline, init)` | the same, but waits for the other thread's `init`; `None` only once `deadline` has passed on the world's clock and a last look still finds no value | on the world's futex, to the deadline |
| [`World::install`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.install)`(&cell, value)` | the stored value: `value`, unless one was already published | never, and always answers |

`cached` follows the waiting rule of chapter [02](02-waiting.md): the plain verb never waits.
`cached_by` takes the rule's last look: after a futex wait that timed out it reads the value
pointer once more, so a value published as the wait ended is answered, not `None`.
`install` exists for a library that builds its value first (a gate made from a device scan, then
handed to the cell): it must not see "nothing yet" from a cell it is filling. An `init` running
in another thread at that moment **loses**: its value is dropped, and its look answers the
installed one.

`init` may call the world's parts, and may look at *other* cells. Values are `&'static T`: once
handed out, a value lives for the rest of the process, and its `Drop` never runs.

### 3b. A world's own cells, or the process's

Every world forwards the three calls to its [`Cells`](https://docs.rs/worldports/0.3.0/worldports/struct.Cells.html), passing itself. The scope is a type
parameter, [`PerWorld`](https://docs.rs/worldports/0.3.0/worldports/enum.PerWorld.html) or [`PerProcess`](https://docs.rs/worldports/0.3.0/worldports/enum.PerProcess.html):

| | [`Cells::new()`](https://docs.rs/worldports/0.3.0/worldports/struct.Cells.html#method.new), `Cells<PerWorld>` | [`Cells::PROCESS`](https://docs.rs/worldports/0.3.0/worldports/struct.Cells.html#associatedconstant.PROCESS), `Cells<PerProcess>` |
|---|---|---|
| where a value lives | in a store of the world's own, keyed by the cell's address | in the `WorldCell` static itself |
| who sees it | that world and its clones only | every world that names the process's cells |
| used by | `parts! {}` by default | `Host`; `parts! { cells: Cells::PROCESS }` |
| sits beside | any `Threads` | real threads and `NoThreads` only |
| cost | a store of about 2 KiB, made at the world's first look and kept for the process | none |

*Why the scope is a type.* A simulated world must not share a value with `Host` threads in the
same process: a real thread could be inside `init` while a simulated one waits for it, outside
the simulator. So `Cells<PerProcess>` is [`Scheduled`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html) only by the real threads (`LibcThreads`) and `NoThreads`, every
`Cells` method is bounded by `Self: Scheduled<W::Threads>`, and a world with a simulated
`Threads` that tries to keep its values in the process's cells does not compile.

[`shares_process_values`](https://docs.rs/worldports/0.3.0/worldports/fn.shares_process_values.html) answers whether a world keeps its values in the process's cells. A
copy of a world is the same world: its `Cells` is a pointer to the same store.

### 3c. Why not `OnceLock`

| | `static OnceLock` / `LazyLock` | `WorldCell` through a world |
|---|---|---|
| one value per | process | world (or the process's, by choice) |
| a second thread while `init` runs | blocks inside std, no deadline | `cached`: `None` at once; `cached_by`: the world's futex, to a deadline |
| under a simulator | the block is invisible, and the run stops | the wait goes through the world, so it is scheduled |
| `init` makes world calls | a value made through one world is seen by every other | each world makes its own |
| a re-entrant `init` | unspecified; today a deadlock | a panic naming the type |
| a panicking `init` | `OnceLock` stays empty; `LazyLock` is poisoned and panics forever | the cell is empty again, and the next look runs `init` |
| a fork while another thread is in `init` | the child waits forever | the child runs its own `init` |

`OnceLock` is still right for a value that makes no world call and depends on nothing a world
controls (a compiled regular expression, a lookup table). The world-lint list
([12](12-staying-in-the-world.md)) flags it in world-bound code so the choice is deliberate.

### 3d. A panicking `init`, and a re-entrant look

When a look claims a cell it arms a **guard**. If `init` panics, the guard's drop puts the state
word back to `EMPTY`, removes the claim from the thread's list, and wakes every waiter (if any
is counted); then the panic continues to the caller. The next look, on any thread, runs `init` again, and a
`cached_by` that was waiting wakes, finds the cell empty, and claims it itself.

*What goes wrong without the guard:* the word would stay `RUNNING` forever, and every later
`cached` would answer `None` and every `cached_by` time out, for the rest of the process.

Each thread keeps a short list of the cells it is initialising, innermost last. A look that finds
a cell `RUNNING` in this generation checks the list: if this very thread holds the claim, the
look is from inside the cell's own `init`, and it **panics**, naming the value's type, rather
than waiting for itself. The list holds at most [`MAX_NESTED_INITS`](https://docs.rs/worldports/0.3.0/worldports/constant.MAX_NESTED_INITS.html) (16) claims; a claim past
it panics before marking anything.

### 3e. The fork generation

A child of `fork` has a copy of every state word, including the `RUNNING` marks of threads that
did not come along. The mark therefore carries a **generation**: `RUNNING` is stored as
"generation + 1". The process's generation sits on a page the kernel zeroes in every child that
gets its own copy of memory (`madvise(MADV_WIPEONFORK)`), and a child takes a generation above
every one its ancestors issued. That page is the cells' own: the fork guard of chapter
[16](16-fork.md) keeps its token on a separate page of the same kind. In the child, a mark from the parent's generation is **stale**:
whoever made it is not coming back, so a look treats the cell as empty and claims it.

```text
  parent, generation 1                     child, generation 2
  ────────────────────                     ───────────────────
  thread B: in init for CELL               (thread B does not exist here)
  CELL state = RUNNING(1)
         fork() by thread A ─────────────► CELL state = RUNNING(1): a copy
                                           thread A: cached(&CELL) sees RUNNING(1) ≠ RUNNING(2)
                                             → stale: claims it, runs its own init
  thread B finishes: CELL = DONE           (the parent's cell is untouched: separate memory)
```

That handles threads that vanished. The **forking thread itself** may be inside an `init` when
it forks (a library that forks a helper while building its gate). In the child that thread
*does* exist and will finish its `init`, so its claim must not look stale, or a second thread
in the child would run `init` again. So worldports registers a `pthread_atfork` **child
handler** at load time, before `main`, from an `.init_array` constructor. glibc runs it in the
child, on the child's only thread, before `fork` returns there. It moves the process to the new
generation and **re-marks** each cell on the forking thread's list as `RUNNING` in that
generation, by compare-exchange, skipping a word already `DONE`.

```text
  parent, generation 1                     child, generation 2
  thread A: in init for OWN                 fork's child handler (glibc runs it):
  OWN state = RUNNING(1)                      generation := 2
  A calls fork() inside init ─────────────►   re-mark A's claims: OWN = RUNNING(2)
                                            a thread the child starts: cached(&OWN) → None
                                            thread A's init returns: OWN = DONE (in the child)
```

**`enter_forked_child` and its one legal moment.** Some ways of making a child run no
`pthread_atfork` handler: glibc's `_Fork`, and a raw `clone` system call without `CLONE_VM`. Such
a child still has its own copy of memory, so the wiped page gives it a fresh generation at its
first look, and vanished threads' marks still read as stale. Only the re-mark of the forking
thread's own claims is missing. A fork server or a test harness that keeps using a world's cells
in such a child calls [`enter_forked_child`](https://docs.rs/worldports/0.3.0/worldports/fn.enter_forked_child.html) to do what the handler would have done. It is
`unsafe`, and there is exactly one moment it may be called:

- in a child with **its own copy** of its parent's memory (made by `_Fork`, or `clone` without
  `CLONE_VM`),
- on that child's **only thread**,
- **before any world call**.

Called anywhere else it does harm. In a process that did not fork, it moves the generation for
every world of the process, so a claim another thread still holds looks stale and that cell's
`init` runs twice. In a `vfork` or `CLONE_VM` child, which *shares* its parent's memory, those
writes land in the parent. Such a child must only `exec` or `_exit`. In a debug build,
`enter_forked_child` aborts the process when the generation page shows it was not wiped (a
memory-sharing child, a child the handler already ran in, or one that already looked at a cell).
The check misses one harmless case: a memory-sharing child whose parent never looked at a cell.
Chapter [16](16-fork.md) runs it in a real `_Fork` child.

A value already `DONE` before the fork is simply kept: the child reads it like any other memory.

### 3f. Scheduling points

Under a simulator the cells make a scheduling point (chapter [15](15-simulation.md)) when a look
claims a cell, when it answers `None`, when an `init` ends, and on every `install`, through the
thread's [`Scheduler`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduler.html) hook. A look that finds the value makes none, so a hot path that reads a
cached gate pays no hand-off. Each point is made where no claim is half-taken, so a simulator
that ends a run by unwinding from a point leaves no mark behind.

The cells also tell the hook which thread is making which value: `init_began(cell)` right after
a look claims a cell, and `init_ended(cell)` right after the cell's word moves (to done, or back
to empty when `init` panicked) and before its waiters are woken, with no scheduling point between
and on the unwinding path too. The cell is named by a
[`CellId`](https://docs.rs/worldports/0.3.0/worldports/struct.CellId.html), the address of its
state word. A simulator uses the pair to draw a wait on a cell as an edge to the thread in
`init`, so two `init`s waiting on each other's cells show as a deadlock it can name (chapter
[15](15-simulation.md), section 3b). The cells build the guard that empties a cell before they
call `init_began`, so a hook that unwinds leaves the cell empty, not marked with nobody to end
it. On `Host`, with no hook, each call is one thread-local load.

-----

## 4. Usage

**Made once, then one load.** `cached_by` waits for another thread's `init` if there is one; the
second look finds the value and returns the same `&'static`.

```rust
use std::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::Duration,
};

use worldports::{WorldCell, prelude::*};
use worldports_host::Host;

/// An SPX options book's static layout, made once per world.
struct Layout {
    strikes: Vec<u32>,
}

static LAYOUT: WorldCell<Layout> = WorldCell::new();
static BUILDS: AtomicUsize = AtomicUsize::new(0);

/// Returns the world's layout, waiting up to a second for a thread already making it.
fn layout<W: World>(w: &W) -> Option<&'static Layout> {
    w.cached_by(&LAYOUT, w.clock().now() + Duration::from_secs(1), || {
        BUILDS.fetch_add(1, SeqCst);
        Layout { strikes: (5800..=6000).step_by(25).collect() }
    })
}

let first = layout(&Host).expect("made in time");
let again = layout(&Host).expect("made");
assert!(ptr::eq(first, again), "one value, handed out twice");
assert_eq!(first.strikes.len(), 9);
assert_eq!(BUILDS.load(SeqCst), 1);
```

Notice that the library holds only the key: nothing outside a world can read `LAYOUT`, since a
`WorldCell` has no `get`.

**Each world its own value, or the process's.** Two `parts! {}` worlds keep their own values;
`Host` and a world built with `Cells::PROCESS` share one.

```rust
use worldports::{Cells, WorldCell, prelude::*, shares_process_values};
use worldports_host::{Host, parts};

static FEED: WorldCell<&'static str> = WorldCell::new();

let test_world = parts! {};
let other = parts! {};
assert_eq!(Host.cached(&FEED, || "spx-live"), Some(&"spx-live"));
assert_eq!(test_world.cached(&FEED, || "spx-replay"), Some(&"spx-replay"));
assert_eq!(other.cached(&FEED, || "spx-other"), Some(&"spx-other"));

assert_eq!(test_world.clone().cached(&FEED, || "unused"), Some(&"spx-replay"), "a copy is the same world");
let beside_host = parts! { cells: Cells::PROCESS };
assert_eq!(beside_host.cached(&FEED, || "unused"), Some(&"spx-live"), "the process's value");

assert!(shares_process_values(&Host));
assert!(!shares_process_values(&test_world));
```

Notice that the test world never saw `"spx-live"`: the value made through `Host` stayed with the
worlds that share the process's cells.

**Another thread is making it: `None`, a deadline, and an install that wins.** A thread holds a
cell in its `init` until released. Meanwhile the plain look answers at once, the waiting look
answers at its deadline, and an install publishes a value that the running `init` then loses to.

```rust
use std::{sync::mpsc, time::Duration};

use worldports::{WorldCell, prelude::*};
use worldports_host::Host;

static GATE: WorldCell<u32> = WorldCell::new();

let (started, in_init) = mpsc::channel();
let (release, released) = mpsc::channel::<()>();
let deadline = Host.clock().now() + Duration::from_secs(5);
let mut builder = Host.threads().spawn("gate-builder", move || {
    Host.cached(&GATE, || {
        started.send(()).expect("the test waits");
        released.recv().expect("the test releases");
        1 // this thread's own value: it will lose to the install
    })
    .copied()
})?;
in_init.recv().expect("init started");

assert_eq!(Host.cached(&GATE, || 2), None, "another thread is in init");
let soon = Host.clock().now() + Duration::from_millis(20);
assert_eq!(Host.cached_by(&GATE, soon, || 2), None, "still in init at the deadline");
assert_eq!(Host.install(&GATE, 3), &3, "an install always answers");

release.send(()).expect("init waits");
let theirs = Host.threads().join_by(&mut builder, deadline)?.expect("ended").expect("no panic");
assert_eq!(theirs, Some(3), "the running init lost, and answered the installed value");
# Ok::<(), std::io::Error>(())
```

Notice that `init` still ran to the end: an install does not interrupt it, it only wins the
publication, and the loser's value is dropped.

**A panicking `init`, and a look from inside `init`.** Both leave the cell empty, ready for the
next look.

```rust
use std::panic::catch_unwind;

use worldports::{WorldCell, prelude::*};
use worldports_host::Host;

/// The SPX dividend yield, as a fraction.
static YIELD: WorldCell<f64> = WorldCell::new();

let failed = catch_unwind(|| Host.cached(&YIELD, || panic!("no SPX yield published yet")));
assert!(failed.is_err());
assert_eq!(Host.cached(&YIELD, || 0.0131), Some(&0.0131), "empty again: init ran anew");

/// A multiplier whose initialiser, by mistake, reads itself.
static MULTIPLIER: WorldCell<u32> = WorldCell::new();

let reentered = catch_unwind(|| Host.cached(&MULTIPLIER, || *Host.cached(&MULTIPLIER, || 100).unwrap_or(&0)));
let payload = reentered.expect_err("a re-entrant look panics");
let message = payload.downcast_ref::<String>().expect("a formatted message");
assert!(message.contains("re-entrant initialisation of `u32`"), "{message}");
assert_eq!(Host.cached(&MULTIPLIER, || 100), Some(&100));
```

Notice that the re-entrant look panics where `OnceLock` would deadlock, and the message names
the value's type, which points straight at the cell.

-----

## 5. Guarantees and limits

**Guaranteed:**

- `init` runs at most once per cell, per world, per fork generation, unless it panics; each cell
  has at most one value per world, and it never changes once published.
- `cached` never waits; `cached_by` waits only to its deadline, through the world; `install`
  always answers and never waits.
- A panicking `init` leaves the cell empty and wakes its waiters; a re-entrant look panics,
  naming the type.
- In a child of `fork`, a cell another thread was initialising is claimed afresh, the forking
  thread's own claims stay its own, and every finished value is kept.
- A look that finds the value is one load, and no scheduling point.
- A cell no thread waited for tells the world no `futex_wake`: not at the end of its `init`,
  not when its `init` panics, not at an `install`.
- A cell can be read from inside a thread-local destructor.

**Not guaranteed:**

- **Values are never freed.** A value is a leaked box whose `Drop` never runs, and a world's
  store (about 2 KiB) is kept for the process. Cells are for values made once, not for a cache
  that grows.
- **`init` may run more than once across forks**: once in the parent and once in a child that
  forked while another thread was in `init`. Each process gets one value.
- **A memory-sharing child (`vfork`, `CLONE_VM`) is not covered.** It shares the parent's state
  words; it must only `exec` or `_exit`, and must never call `enter_forked_child`.
- **A child made without glibc's `fork`** (`_Fork`, a raw `clone`) that keeps using the cells
  must call `enter_forked_child` first; otherwise a cell its forking thread was initialising can
  run `init` twice in the child.
- **No ordering between different cells.** Two cells made by two threads are two independent
  publications.

-----

## 6. Checklist

- A value made once and read through a world is a `static WorldCell<T>` read with
  `w.cached`, `w.cached_by` or `w.install`, never a `static OnceLock` whose `init` calls the world.
- The `None` from `cached` is handled: retry later, or use `cached_by` with a deadline.
- A value built before it is stored (from a scan, from configuration) goes in with `install`.
- An `init` never reads its own cell, directly or through a chain of calls.
- Test worlds use `parts! {}` (their own cells) unless the test is about sharing `Host`'s values.
- Values in cells are small and few: they are never freed.
- Code that forks with `_Fork` or a raw `clone` and keeps using a world calls
  `enter_forked_child` first, on the child's only thread; a `vfork` child never does.

-----

## 7. Further reading

- docs.rs: [`WorldCell`](https://docs.rs/worldports/0.3.0/worldports/struct.WorldCell.html),
  [`Cells`](https://docs.rs/worldports/0.3.0/worldports/struct.Cells.html),
  [`World::cached`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.cached),
  [`World::cached_by`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.cached_by),
  [`World::install`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#tymethod.install),
  [`shares_process_values`](https://docs.rs/worldports/0.3.0/worldports/fn.shares_process_values.html),
  [`enter_forked_child`](https://docs.rs/worldports/0.3.0/worldports/fn.enter_forked_child.html),
  [`MAX_NESTED_INITS`](https://docs.rs/worldports/0.3.0/worldports/constant.MAX_NESTED_INITS.html).
- In this guide: [02 The waiting rule](02-waiting.md); [15 Simulation](15-simulation.md) for the
  scheduling points; [16 Fork](16-fork.md) for the cells in a real forked child;
  [12 Staying in the world](12-staying-in-the-world.md) for the `OnceLock` lint.
- std: [`OnceLock`](https://doc.rust-lang.org/std/sync/struct.OnceLock.html) and
  [`LazyLock`](https://doc.rust-lang.org/std/sync/struct.LazyLock.html), for the contrast.
- Linux: [`madvise(2)`](https://man7.org/linux/man-pages/man2/madvise.2.html)
  (`MADV_WIPEONFORK`) and
  [`pthread_atfork(3)`](https://man7.org/linux/man-pages/man3/pthread_atfork.3.html).
