# Staying in the world: the lint that catches a call around `w`

A world only controls the calls that go through it. This chapter is about the ones that don't: a
stray `Instant::now()` or `std::fs::read` in a program written against `W: World`. It covers why
such a call breaks testing and simulation, the **world-lint list** worldports ships to catch them
when the program is built, how to merge it into a crate's `clippy.toml`, how to make a deliberate
exception, and the lesson the atomic type aliases teach about any deny-list. It ends with the
check a simulator makes when the program runs.

-----

## 1. The problem

Some terms first.

| Term | Meaning |
|---|---|
| **raw call** | a call that reaches the outside world without going through `w`: `Instant::now()`, `std::fs::read`, `libc::getpid` |
| **ambient input** | anything a program can read that differs from run to run: the time, randomness, the environment, the process's ID, the files |
| **door** | the world call that replaces a raw call: `w.clock().now()` for `Instant::now()` |
| **clippy** | Rust's linter, run as `cargo clippy` |
| **`disallowed-methods`, `disallowed-types`, `disallowed-macros`** | three clippy lints, configured in a `clippy.toml`, that warn at each use of a listed function, type or macro, printing the reason the list gives |
| **path** | the name code writes for an item: `std::sync::atomic::AtomicU32` |
| **type alias** | a second name for a type: `type Alias = Real;`. The compiler treats both names as one type, but they are two items with two paths |
| **deny-list** | a list of things refused by name, as these three lints are |
| **`#[expect(lint, reason = "..")]`** | an attribute that silences `lint` on one item and is itself a warning if the lint does *not* fire there, so the exception cannot outlive its reason |

Take the feed watchdog of the repository's README, which decides that the SPX quote feed is stale
once no quote has arrived for 60 seconds. Its test runs it in a world with a `ManualClock`, moves
the clock 61 seconds, and checks that it says "stale", without waiting a minute. Now suppose one
helper inside it is written as

```text
fn quote_arrived(&mut self) {
    self.last = std::time::Instant::now();      // a raw call: the real clock, not w's
}
```

The program still compiles and still works in production. But the test now mixes two clocks: the
`ManualClock` it moves and the machine's real one, which it does not. Depending on how the two
readings happen to compare, the test passes, fails, or passes on a fast machine and fails on a
loaded one. In a simulator, which replays a failing run from its seed, the same raw call makes the
replay diverge from the run it was meant to repeat, and the bug it was chasing disappears.

The same holds for every ambient input. A `HashMap` built with `HashMap::new()` draws its hash
keys from the kernel's randomness, so its iteration order differs between two runs with one seed.
A `std::thread::spawn` starts a thread the simulator cannot schedule. A `libc::getpid` answers the
real ID where the test expected the simulated one. Each is one line, easy to write and hard to
spot in review.

-----

## 2. The idea: two nets, one at build time and one at run time

```text
   a raw call in the program's source
          │
          ▼
   build time: clippy with the world-lint list ── listed? ── yes ──► warning at the line,
          │                                                          naming the door
          │ not listed (a C library's call, a dependency's code,
          │ a name the list missed)
          ▼
   run time: a simulator's trap ── the run makes a call outside the world ──► the run stops,
                                                                              reporting the call,
                                                                              the seed, the schedule
```

The **lint** is the early warning. It runs on every build, costs nothing at run time, and points
at the exact line with the world call to use instead. But it only knows names: it cannot see a C
library's calls, a dependency's code, or a name nobody put on the list.

The **trap** is the guarantee. A simulator that runs each scenario in its own process can stop
any call that reaches the kernel from outside the world, whatever its source, and report it with
the seed that reproduces it. worldports itself does not trap; that is a simulator's job, and the
contract leaves room for it (section 5).

-----

## 3. How worldports does it: the world-lint list

### 3a. What the list is

The `worldports` package ships `world-lint.toml`, three arrays in clippy's format: some
430 `disallowed-methods` entries, 44 `disallowed-types` entries and 2 `disallowed-macros`
entries. Every entry's reason names its door:

```toml
disallowed-methods = [
  { path = "std::thread::sleep", reason = "a sleep: `clock.sleep_by(deadline)`" },
  { path = "std::process::id", reason = "`os.getpid()`" },
  { path = "libc::getpid", reason = "`os.getpid()`", allow-invalid = true },
  # ...
]
disallowed-types = [
  { path = "std::fs::File", reason = "the files part: `fs.*`" },
  # ...
]
```

It is generated, never edited by hand. The generator (`cargo xtask lint-list` in the repository)
builds it from two sources: the table of every raw call worldports-host itself makes
([`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html)),
and a table of the other ambient inputs (the clocks, randomness, threads, std's locks and
channels, the environment, CPU feature detection, the dynamic linker). The dynamic linker's
calls (`libc::dlopen`, `dlsym` and the rest, `libloading`'s `Library`) are in the second table:
no `Kernel` method makes them, and `RAW_CALLS` names them all as one admission,
`RawCall::DynamicLinker`. Their reason names the `loader` doors (`loader.open`, `loader.open_set`, `loader.symbol`, ...), since a symbol looked
up around the world reaches a library a simulated world's loader never sees. A path in a crate the program may not use
(`rand`, `tokio`, `libc`) carries `allow-invalid = true`, so clippy does not complain that it
cannot find it.

### 3b. Merging it into a crate

**Where to get the list.** `world-lint.toml` is part of the published `worldports` package, at its
root, so it is on disk once Cargo has fetched the crate: in Cargo's registry sources,
`$CARGO_HOME/registry/src/<index>/worldports-0.3.0/world-lint.toml` (`$CARGO_HOME` is `~/.cargo`
unless set). The same file is in the repository at
[`crates/worldports/world-lint.toml`](https://github.com/serle/worldports/blob/main/crates/worldports/world-lint.toml);
take it from the tag of the release you depend on, so the list matches the API. 0.3 offers no
command that does the merge for you: it is a copy, redone at each upgrade.

Clippy reads one `clippy.toml`, the one beside the crate's `Cargo.toml` or in a directory above
it. To keep a crate inside the world, copy the list's three arrays into that file. If the file
already has one of the arrays, put the entries of both into one array: a key may appear only once
in TOML.

```toml
# clippy.toml of a crate whose code must reach the outside only through `w`
msrv = "1.100"                      # the crate's own settings stay

disallowed-methods = [
  # the crate's own entries, if any, then every entry of world-lint.toml's array
]
disallowed-types = [
  # ...
]
disallowed-macros = [
  # ...
]
```

```text
   my-workspace/
   ├── Cargo.toml
   ├── clippy.toml            <- the shared settings, and the merged arrays, for every crate below
   ├── app/                      (a binary's main may still call what it likes: see below)
   └── crates/
       └── quotes/
           ├── Cargo.toml
           └── src/            code written against W: World, linted by ../../clippy.toml

   from: $CARGO_HOME/registry/src/<index>/worldports-0.3.0/world-lint.toml   (copied, not linked)
```

A crate that needs different settings from its neighbours (the binary, say) gets its own
`clippy.toml` beside its `Cargo.toml`, which clippy then reads instead.

Merge it only where the rule holds: the crates written against `W: World`. A binary's `main`,
which builds `Host` and hands it down, and a test harness may call what they like.

### 3c. A deliberate exception: `#[expect]`

Some raw uses are right. A `static` cannot hold a world value, so a counter a signal handler bumps
has to be std's atomic; a `OnceLock` whose initialiser makes no world call needs no world. The
list's reasons say how to mark each one. A word another party lays out (memory a device or a C
library writes) needs no exception: code generic over the world views it in place with
`AtomicOf::<W, V>::from_ptr`, as the atomics' reason says.

| Kind | Escape the reason prescribes |
|---|---|
| a static that cannot be a value | `#[expect(clippy::disallowed_types, reason = "outside the world: ..")]` |
| code that is not generic over a world | `#[expect(clippy::disallowed_types, reason = "outside the world: ..")]` |
| an initialiser that makes no world call | `#[expect(clippy::disallowed_methods, reason = "no world call: ..")]` |
| a map whose hasher is seeded from the world | `#[expect(clippy::disallowed_types, reason = "seeded from the world: ..")]` |

`expect`, not `allow`: if the code changes so that the lint no longer fires there, `expect`
itself warns (`unfulfilled_lint_expectations`), and the stale exception is found. An `allow`
would sit there silently forever.

-----

## 4. The atomic aliases: a deny-list must list every name

### 4a. A list that names one atomic

Suppose a deny-list denies std's atomics with one entry, `std::sync::atomic::Atomic`. It never
fires. To see why, look at how std defines its atomics in Rust 1.100
(`core/src/sync/atomic.rs` in the toolchain's source):

```text
pub struct Atomic<T: AtomicPrimitive> { v: UnsafeCell<T::Storage> }   // unstable: generic_atomic

pub type AtomicBool   = Atomic<bool>;                                  // stable since 1.0
pub type AtomicPtr<T> = Atomic<*mut T>;
pub type AtomicU32    = Atomic<u32>;      // and AtomicU8 .. AtomicU64, AtomicI8 .. AtomicI64,
                                          //     AtomicUsize, AtomicIsize, from one macro
```

There is one generic type, and every familiar name is an alias of it. Ask the compiler for the
type's own name and it says so; this line, run for this chapter, prints
`core::sync::atomic::Atomic<u32>`:

```text
println!("{}", std::any::type_name::<std::sync::atomic::AtomicU32>());
```

Clippy's `disallowed-types` does not look through aliases. It matches **the path the code names**:
code that writes `AtomicU32` names the alias `AtomicU32`, a different item from the struct
`Atomic`, so a list holding only `Atomic` matches nothing. Run with that list (clippy 1.100, for
this chapter), a program that makes an `AtomicU32` gets no warning at all:

```text
== only `std::sync::atomic::Atomic` listed
    Checking aliasprobe v0.0.0
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.03s
```

It is worse than silent. If the list's reason tells users to mark a legitimate static with
`#[expect(clippy::disallowed_types, ..)]`, that `expect`, with nothing for it to expect, is itself
a warning:

```text
warning: this lint expectation is unfulfilled
 --> src/main.rs:3:10
  |
3 | #[expect(clippy::disallowed_types, reason = "outside the world: a count the signal handler bumps")]
  |          ^^^^^^^^^^^^^^^^^^^^^^^^
```

### 4b. The fix, and the check that keeps it fixed

worldports' list names every alias by its own path: `Atomic`, `AtomicBool`, `AtomicI8`, `AtomicI16`,
`AtomicI32`, `AtomicI64`, `AtomicIsize`, `AtomicU8`, `AtomicU16`, `AtomicU32`, `AtomicU64`,
`AtomicUsize` and `AtomicPtr`, each under `std::sync::atomic`. With `AtomicU32` listed, the same
program is flagged where it names the type:

```text
warning: use of a disallowed type `std::sync::atomic::AtomicU32`
 --> src/main.rs:4:23
  |
4 |     let quotes_seen = AtomicU32::new(0);
  |                       ^^^^^^^^^
  |
  = note: the world's atomics: `AtomicOf<W, V>`
```

The `std::` path also catches code that writes `core::sync::atomic::AtomicU64`: std re-exports
core's alias, so both paths name one item.

A list can rot the same way again, so the repository's CI checks it by running it. `cargo xtask
lint-list --check` regenerates the list and refuses a committed one that differs; then it builds a
small **probe crate** whose `main` makes one denied input per line (an `AtomicU32`, a
`core::sync::atomic::AtomicU64`, an `AtomicBool`, a `HashMap::default()`, a
`std::thread::sleep`, ...), runs clippy on it with the list, and fails on any line clippy did not
flag, or on any warning about the list itself (a path that does not exist, or names a function
where a type was meant).

```text
   probe line                                    clippy flagged it?
   ───────────────────────────────────────────   ──────────────────
   let _ = std::sync::atomic::AtomicU32::new(0);         yes ── ok
   let _ = core::sync::atomic::AtomicU64::new(0);        yes ── ok
   let _: HashMap<u8, u8> = HashMap::default();          yes ── ok
   ...                                                   no  ── the check fails, naming the line
```

### 4c. The general lesson

**A deny-list keyed by name must list every name the thing is reachable by.** The atomics are
one case. Three more of the same kind are easy to miss, and worldports' list covers each:

- **`HashMap::default()`.** Denying only `std::hash::RandomState`, the hasher that reads the
  kernel's entropy, is not enough: `HashMap::default()`, `HashMap::from([..])` and `.collect()` into a
  `HashSet` never write `RandomState`: it is the map's default type parameter, filled in by the
  compiler. So the list denies `HashMap` and `HashSet` as types too.
- **`started.elapsed()`.** `Instant::elapsed` reads the clock on a line that never writes
  `Instant::now`. It is listed on its own.
- **`let (tx, rx) = channel()`.** Names no denied type at all, so `mpsc::channel` and
  `sync_channel` are listed as functions.

The same reasoning tells you when to trust the list less: a macro of yours that expands to a raw
call, a `type` alias of your own for a std type, a re-export under another name. Each is a name
the list cannot know. The runtime trap of section 5 is the net for those.

-----

## 5. The runtime trap, a simulator's job

A simulator that must guarantee "every input of this run came through the world" cannot rely on
names. It checks what the program *does*. The usual shape, on Linux: each simulated run gets a
process of its own, and before the program's first instruction the simulator arms a seccomp filter
([`seccomp(2)`](https://man7.org/linux/man-pages/man2/seccomp.2.html)) that sends every system call
made from outside its own code to a listener in another process, and makes the time and
cycle-counter reads that bypass the kernel fault. A call that is not the world's ends the run,
with a report naming the call, the seed and the schedule, so it replays.

The contract has a place for that ending:
[`RunEnd::Stopped`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.RunEnd.html)
covers "made a call the simulator traps" (chapter [15](15-simulation.md),
chapter [17](17-conformance.md)). What such a trap cannot see either (an instruction like
`rdrand` that no fault exists for, memory a device writes, the AArch64 counter register reads) is
for the simulator to state.

-----

## 6. Usage

**A type alias, seen by the compiler.** A type alias is a second name for one type: the compiler sees one type, the lint sees two paths.

```rust
use std::{any::type_name, sync::atomic::{AtomicBool, AtomicU32, AtomicU64}};

assert_eq!(type_name::<AtomicU32>(), "core::sync::atomic::Atomic<u32>");
assert_eq!(type_name::<AtomicU64>(), "core::sync::atomic::Atomic<u64>");
assert_eq!(type_name::<AtomicBool>(), "core::sync::atomic::Atomic<bool>");
```

Notice that the printed name is the generic struct's, not the alias the code wrote: the alias
leaves no trace in the type, only in the source.

**Staying in the world.** A quote counter and its timestamp, written against `W: World` with the
world's atomic and clock instead of std's.

```rust
use std::sync::atomic::Ordering;

use worldports::{AtomicOf, Timestamp, prelude::*};
use worldports_host::{Host, ManualClock, parts};

/// Counts SPX quotes, and remembers when the last one arrived.
struct QuoteTally<W: World = Host> {
    w: W,
    seen: AtomicOf<W, u64>, // on `Host`, std's `AtomicU64`; under a simulator, its own
    last: Timestamp,
}

impl<W: World> QuoteTally<W> {
    fn new(w: W) -> Self {
        let last = w.clock().now();
        Self { w, seen: AtomicOf::<W, u64>::new(0), last }
    }

    fn quote_arrived(&mut self) {
        self.seen.fetch_add(1, Ordering::Relaxed);
        self.last = self.w.clock().now(); // not `Instant::now()`
    }
}

let clock = ManualClock::at("2026-12-11T14:30:00Z");
let mut tally = QuoteTally::new(parts! { clock: clock.clone() });
clock.advance(std::time::Duration::from_secs(5));
tally.quote_arrived();
assert_eq!(tally.seen.load(Ordering::Relaxed), 1);
assert_eq!(tally.last, clock.now()); // the test's clock, which moved only when told
```

Notice that [`AtomicOf<W, u64>`](https://docs.rs/worldports/0.3.0/worldports/type.AtomicOf.html)
names neither `Atomic` nor `AtomicU64`, so the lint stays quiet, though on `Host` it is the same
type: the lint is about what code names, and code that names the
world's alias asks the world.

**A deliberate exception.** A static the signal handler bumps cannot be a world value, so it keeps
std's type under an `expect` whose reason says why.

```rust
use std::sync::atomic::{AtomicU32, Ordering};

#[expect(clippy::disallowed_types, reason = "outside the world: a static, which holds no world value")]
static RELOADS_ASKED: AtomicU32 = AtomicU32::new(0);

RELOADS_ASKED.fetch_add(1, Ordering::Relaxed);
assert_eq!(RELOADS_ASKED.load(Ordering::Relaxed), 1);
```

Notice the form of the escape: under clippy with the list, the `expect` is fulfilled; if the
static is ever rewritten to use the world's type, the `expect` warns and is removed.

-----

## 7. Guarantees and limits

**worldports promises:**

- `world-lint.toml` is generated from the raw calls worldports-host makes and a table of ambient
  inputs, never edited by hand, and every entry's reason names the world call that replaces it.
- Each path the list names that a machine with std, `libc` and worldports-host can resolve does
  resolve, to an item of the kind its array says; and clippy flags every line of the CI probe
  (`cargo xtask lint-list --check`).

**It does not:**

- See through names it does not list: a macro or a `type` alias of the program's own, or a
  re-export under another name.
- See code it does not lint: a dependency's source, a C library's calls, a `syscall` whose
  number is an argument, inline assembly.
- Check an `allow-invalid` path on a machine that lacks its crate: an entry for `rand` is checked
  only where `rand` is a dependency.
- Trap anything at run time. A simulator does that, as section 5 describes.

-----

## 8. Checklist

- Every crate written against `W: World` has the list merged into its `clippy.toml`, and CI
  runs `cargo clippy` with warnings denied.
- The merge is redone when worldports is upgraded: the list grows with the world.
- Each exception is an `#[expect(..)]`, never an `#[allow(..)]`, with a reason in the form the
  list prescribes.
- No program-local alias or macro hides a std atomic, map, clock or thread call from the lint.
- A map that must be a `HashMap` takes a hasher seeded from `w.random()`, not
  `RandomState`, and carries the `#[expect]` of the exception table in section 3c.
- Any deny-list you write yourself is checked by a probe that must be flagged line by line,
  with one line per name a thing is reachable by.

-----

## 9. Further reading

- The list: `crates/worldports/world-lint.toml` in the
  [repository](https://github.com/serle/worldports), and its generator,
  `xtask/src/world_lint.rs`.
- docs.rs: [`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html),
  [`AtomicOf`](https://docs.rs/worldports/0.3.0/worldports/type.AtomicOf.html),
  [`AtomicWord`](https://docs.rs/worldports/0.3.0/worldports/trait.AtomicWord.html),
  [`RunEnd`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.RunEnd.html).
- In this guide: [13 Threads](13-threads.md) for the world's atomics and locks;
  [15 Simulation](15-simulation.md) for what a simulator schedules;
  [17 Conformance](17-conformance.md) for the seam a simulator implements.
- Clippy: [`disallowed_methods`](https://rust-lang.github.io/rust-clippy/master/index.html#disallowed_methods),
  [`disallowed_types`](https://rust-lang.github.io/rust-clippy/master/index.html#disallowed_types),
  and [configuring clippy](https://doc.rust-lang.org/clippy/configuration.html).
- Rust: the [`expect` attribute](https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-expect-attribute),
  and the [`generic_atomic` tracking issue](https://github.com/rust-lang/rust/issues/130539) behind
  `Atomic<T>`.
