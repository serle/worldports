# Conformance: writing a world, and proving it keeps the contract

Every trait in worldports is open: a test double can replace one part, and a simulator can
implement the whole world. This chapter is about doing that and knowing it is right. It covers
writing one part or a whole world, the **conformance cases** in
[`worldports::conformance`](https://docs.rs/worldports/0.3.0/worldports/conformance/index.html)
that check a world's answers against the contract, the
[`Breach`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.Breach.html) a failing case
reports, how to run the cases (including the ones that fork, through a
[`Forker`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Forker.html)), and the
[`Simulator`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Simulator.html) seam
for the cases only a simulator can run.

-----

## 1. The problem

Some terms first.

| Term | Meaning |
|---|---|
| **contract** | the crate `worldports`: `World`, its parts' traits, and the rules their docs state ("a plain call never blocks", "a deadline reached is `None`") |
| **implementation** | a type that implements part of the contract. `Host` (in `worldports-host`) is the reference one |
| **part** | one trait of a world: `Clock`, `Fs`, `Random`, `Processes`, ... |
| **double** | a stand-in for a part in a test: an in-memory file system, a randomness from a fixed seed |
| **stand-in** | a part worldports ships that refuses every call that can fail (`NoFs`, `NoProcesses`, ...) |
| **simulator** | a world that runs the program's threads one at a time, choosing the order from a seed, and answers every call from a model (chapter [15](15-simulation.md)) |
| **conformance case** | one function that drives a world through the contract and checks one rule: `random_fills`, `wait_deadline`, `child_status` |
| **breach** | the first rule a case saw broken: the case, the call, and what the world answered |

A double is written to make one test easy, and it tends to answer the way its author expected,
not the way the contract says. Suppose a hand-written network double answers "nothing to read
yet" with `Err(WouldBlock)`, as a raw socket would, where the contract says `Ok(None)`. The
program's code under test retries on any error, so its test passes. On `Host`, which answers
`Ok(None)`, the same code takes another branch, one no test ever ran. The double made the test
pass by disagreeing with production.

Or a randomness double fills every buffer with zeros, to make a test repeatable. A program that
draws two session keys gets the same key twice, and nothing in its tests notices.

These bugs live in the space between a double and the real thing. A simulator multiplies them: it
answers every call of every part, so one wrong answer anywhere quietly changes what every
simulated run tests.

-----

## 2. The idea: one suite, run on every world

The contract's rules are written down once, as code: one function per rule, written against the
contract alone. Any world (the reference `Host`, a `parts!` mix, a double, a whole simulator) runs
the same functions and must pass the same cases `Host` passes.

```text
          worldports::conformance                          worlds it runs on
   ┌──────────────────────────────────┐
   │ random_fills(&w)                 │            ┌─► Host                  ─► Ok(())
   │ clock_never_backwards(&w)        │            ├─► parts! { .. }         ─► Ok(())
   │ wait_deadline(&w)                │  ── &w ──► ├─► your double in parts! ─► Ok(()) or Breach
   │ child_status(&w)                 │            ├─► your whole World      ─► Ok(()) or Breach
   │ ...  (one function per rule)     │            └─► (with a Forker, a Simulator: section 3e, 3f)
   │ uses only the contract, no unsafe│
   └──────────────────────────────────┘
```

The analogy is a driving test. The examiner does not care how the car was built; the same route,
the same checks, for every car. A car built by a hobbyist that passes is as road-legal as the
factory's.

-----

## 3. How worldports does it

### 3a. Writing one part

A part is a type that implements its trait and is `Clone + Send + Sync` (it is its own handle: a
part that keeps state shares it behind an `Arc`). Three rules make it fit into a world:

- **It is [`Scheduled`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html) by the
  world's `Threads`.** A part that never blocks a thread in the kernel is scheduled by every
  `Threads`, and says so in one line: `impl<T: Threads> Scheduled<T> for MyPart {}`. Without the
  bound, a part that blocks in the kernel could sit beside a simulator's threads and hang a run
  the simulator cannot see into.
- **Every call that can fail has a default answering `Unsupported`,** so a double implements only
  the calls its tests reach. The calls that cannot fail (process identity, futex waits, the fork
  guard) are required.
- **The values it returns have public constructors,** so a double can build them.

A part goes into a world through `parts!`, which fills every other part with `Host`'s:
`parts! { random: MyRandom::new() }`.

### 3b. Writing a whole world

A whole world implements [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html):
it names its parts as associated types and hands them out. The bounds on those associated types
say which resources cross between parts (a file is a descriptor the system calls part can map, a
child is a descriptor a poller can hold), so code generic over a world needs no bounds of its own.
For each part the world does not have, it names a stand-in: `NoFs`, `NoEnv`, `NoOs`, `NoNet`,
`NoShm`, `NoLoader`, `NoRandom`, `NoThreads`, `NoProcesses`, `NoSignals`.

The repository's `outside` fixture (`tests/world/fixtures/outside`) is a whole world built from
the contract alone: a hand-moved clock, one thread, seeded randomness, files and shared memory in
memory, no network. It is the worked example to read before writing one. Its endpoints and stores
are its own `Offline` type, which answers every call `Unavailable`, the shape chapter
[10](10-other-parts.md), section 3c, shows: a world on the contract alone cannot forward them to
`Host`'s.

### 3c. The cases, and what a breach says

The cases are grouped by part, and named for the rule they check:

| Part | Some of its cases |
|---|---|
| clock | `clock_never_backwards`, `sleep_by_deadline`, `wall_time_is_wall` |
| files | `fs_round_trip`, `fs_missing_is_not_found`, `fs_rename`, `rename_noreplace`, `positional_shared` |
| randomness | `random_fills` |
| system calls | `process_identity`, `eventfd_counter`, `futex_deadline`, `poll_shape`, `poller_level_and_edge`, `setfl_keeps_nonblocking` |
| network | `loopback_stream`, `connect_refused`, `orderly_close`, `datagram_truncation`, `net_nothing_yet_is_none` |
| threads and cells | `threads_spawn_join`, `threads_join_deadline`, `threads_lock_deadline`, `threads_condvar`, `threads_cached_look` |
| processes | `child_status`, `wait_deadline`, `missing_program`, `pipe_round_trip`, `pipe_broken`, `readable_on_exit` |
| signals | `subscribe_and_raise`, `signals_coalesce`, `no_cross_delivery`, `refused_signals`, `signal_child` |
| ring | `push_hands_back`, `ring_enter_deadline`, `ring_cancel`, `ring_foreign_claim` |
| fork (with a `Forker`) | `threads_fork_guarded`, `child_after_fork`, `subscription_after_fork`, `ring_forked`, `threads_cached_fork` |
| simulator only | `threads_sim_cached_wait`, `threads_sim_deadlock`, `sim_replay`, `sim_bounded_report`, `sim_trap_answers`, `sim_trap`, `sim_inputs_replay`, `sim_trap_fault` |

The timing cases read every time on **the world's own clock**, so they hold under a `ManualClock`
or a simulator's time as well as real time. A `_by` call must answer "nothing yet" no sooner than
its deadline, and soon after it (the cases allow 2 s of scheduling delay); a plain call must
answer at once, checked on a descriptor made blocking first, so a world that passes the
descriptor's own blocking flags through is caught.

A case answers `Ok(())`, or the first rule it saw broken, as a `Breach`:

```text
   Breach::Setup  { case, call, source }   a call the case needed to set itself up failed,
                                           so the rule was never reached. A world that does
                                           not serve the part lands here, with its own
                                           `Unsupported`.

   Breach::Answer { case, call, what }     the call answered other than the contract says:
                                           "random_fills: `random.fill` answered the same 4 KiB twice"

   Breach::Child  { case, end }            the check run in a forked child did not pass
```

`breach.case()` and `breach.call()` read the first two fields for a report. The difference
between `Setup` and `Answer` is what tells "this world does not do processes" apart from "this
world does processes wrongly".

Two checks keep their own error types, because what they compare is richer than one answer:
`loader_coherence` (a `Loader`'s answers about one link map agree with each other) and
`fds_truncation` (a network part's cut `recv_fds` hands back descriptors of the world's own type).

### 3d. Running them

Each case is a plain function, so a test calls it. The usual shape is one `#[test]` per case,
running it on each world the crate provides, made by a small macro. Two groups need care:

- **The signal cases change the process's signal dispositions,** for the rest of the process
  (chapter [07](07-processes-signals.md)), and the **fork cases fork it.** Run them in a process of
  their own. Under [nextest](https://nexte.st), which runs each test in its own process, that is
  every test; under `cargo test`, which runs tests as threads of one process, keep them apart.
- **The cases need what they test.** `child_status` runs `sh`; the network cases use the loopback
  interface. A world that does not serve a part answers `Breach::Setup` for that part's cases:
  skip those cases for that world, rather than counting the `Setup` as a pass.

### 3e. The fork cases: a `Forker`

A fork case checks what a world does in a forked child: that a child handle answers `Forked`,
that a subscription's drop leaves the parent's table alone. The case cannot fork by itself,
because how to fork is the world's business: a real world forks the process, and a simulated world
without a scheduler forks its simulated one. So it takes a `Forker`, the caller's way to run a
check in a child:

```text
   case (parent)                         forker.run_in_child(&mut check)
   ─────────────                         ────────────────────────────────────────────
   sets up a resource ──────────────────► fork ─► child: run `check`, report a breach
                                                  on its own stderr, then _exit
                                                  without the parent's destructors
                                                          │
   Ok(()) if ChildEnd::Passed ◄──── how the child ended: Passed, Breached, Panicked, Other
   else Breach::Child { case, end }
```

The child ends with `_exit`, never by returning: a forked child that ran the parent's destructors
would close the parent's resources from the wrong process (chapter [16](16-fork.md)). A world whose
`Threads` is a simulator's scheduler refuses `fork` and runs none of these cases.

### 3f. The cases only a simulator can run: the seam

Some rules are about *interleavings*, the order in which threads' steps happen, and only a world
that controls that order can check them under every order. For those, the case drives the
simulator itself, through the `Simulator` trait:

| Method | What the simulator does |
|---|---|
| `run(seed, program, input)` | runs `program` in a fresh world of its own under `seed`, handing it `input`, and answers how it ended |
| `replay(&schedule, program, input)` | runs it again under a recorded schedule, and answers the end the recorded run had |
| `report_within()` | the real time within which a run that cannot progress ends with a report |
| `simulated_time_within()` | the simulated time past which a wait counts as never ending |
| `longest_input()` | the longest input a run carries; at least 64 KiB, the default |

A case's program is a
[`Program`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Program.html): a plain
function `fn(W, &str) -> Result<String, Breach>` that captures nothing, so a simulator that runs
each run in a fresh process can name it there. What it needs travels as the text input, and what
it saw comes back as text output or a `Breach` (chapter [15](15-simulation.md), section 3f).

A run ends as a [`RunEnd`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.RunEnd.html),
and every end carries the run's seed and its
[`Schedule`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Schedule.html):
`Finished` with the program's output; `Failed` with its breach, printed; `Panicked` with the
payload of a panic that escaped the program; `Stopped` with each thread's call, for a run that
could not progress, made a call the simulator traps, or (in a replay) departed from its schedule;
or `Crashed` with the signal that killed it, a `SIGKILL` from outside the run included. A schedule prints as hex and reads back from it, so a report carries everything needed to
replay a failure.

0.3 ships eight simulator-only cases (the last row of the table in section 3c; chapter
[15](15-simulation.md), section 3f, says what each checks). Between them they reach every
`RunEnd` variant, the input, both bounds, replay, and the names a trap gives a stopped call. A
simulator implements `Simulator` and passes itself to each.

-----

## 4. Usage

**Running cases on `Host` and on a `parts!` world.** The same functions, two worlds.

```rust
use worldports::conformance::{self, Breach};
use worldports_host::{Host, parts};

fn host_passes(case: fn(&Host) -> Result<(), Breach>) {
    case(&Host).expect("Host keeps the contract");
}

host_passes(conformance::random_fills);
host_passes(conformance::clock_never_backwards);
host_passes(conformance::child_status);
conformance::wait_deadline(&parts! {}).expect("a parts! world keeps it too");
conformance::fs_round_trip(&parts! {}).expect("and its files");
```

Notice that a case takes the world by reference and needs nothing else: no fixtures, no setup.

**A randomness part of your own, checked.** The first is a seeded double, which passes; the second
fills with zeros, and the case names the rule it broke. A
[`RandomStream`](https://docs.rs/worldports/0.3.0/worldports/struct.RandomStream.html) is a
reproducible stream of random draws, a pure function of its 32-byte seed; the `Random` part and its streams
are taught in [09](09-memory-random.md).

```rust
use std::{io, sync::{Arc, Mutex}};

use worldports::{Random, RandomStream, Scheduled, Threads, conformance::{self, Breach}};
use worldports_host::parts;

/// Randomness from a fixed seed: every fill draws the next bytes of one stream.
#[derive(Clone)]
struct Seeded(Arc<Mutex<RandomStream>>);

impl<T: Threads> Scheduled<T> for Seeded {} // it never blocks, so any `Threads` schedules it

impl Random for Seeded {
    fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
        self.0.lock().map_err(|_| io::Error::other("poisoned"))?.fill(buf);
        Ok(())
    }
}

/// A "repeatable" double that is too repeatable.
#[derive(Clone)]
struct Zeros;

impl<T: Threads> Scheduled<T> for Zeros {}

impl Random for Zeros {
    fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
        buf.fill(0);
        Ok(())
    }
}

let seeded = Seeded(Arc::new(Mutex::new(RandomStream::from_seed([7; 32]))));
conformance::random_fills(&parts! { random: seeded }).expect("a seeded stream keeps the contract");

let breach = conformance::random_fills(&parts! { random: Zeros }).unwrap_err();
assert!(matches!(breach, Breach::Answer { .. }));
assert_eq!((breach.case(), breach.call()), ("random_fills", Some("random.fill")));
assert_eq!(breach.to_string(), "random_fills: `random.fill` answered the same 4 KiB twice");
```

Notice that the double plugs in with one key of `parts!`, and that the breach is a sentence a test
report can print as it is.

**A world without a part.** The case does not reach its rule, and says so as `Setup`, not `Answer`.

```rust
use std::io;

use worldports::{NoProcesses, conformance::{self, Breach}};
use worldports_host::parts;

let breach = conformance::child_status(&parts! { processes: NoProcesses }).unwrap_err();
match &breach {
    Breach::Setup { call, source, .. } => {
        assert_eq!(*call, "processes.spawn");
        assert_eq!(source.kind(), io::ErrorKind::Unsupported);
    }
    other => panic!("expected a setup breach, got {other}"),
}
```

Notice that this is the answer to expect from a stand-in: a world without processes skips the
processes cases rather than failing them.

**A `Forker` over a real `fork`.** It is compiled here but not run, because a fork case must run in
a process of its own (a test harness runs tests as threads of one process, and forking it copies
whatever the other threads were holding). It calls `fork`, `waitpid` and `_exit` through the
[`libc`](https://crates.io/crates/libc) crate directly, so a program copying it needs `libc` as a
dependency beside `worldports` and `worldports-host`:

```rust,no_run
use std::{io::{self, Write as _}, panic::{AssertUnwindSafe, catch_unwind}};

use worldports::conformance::{self, Breach, ChildEnd, Forker};
use worldports_host::Host;

/// Forks this process for a case's check: the child exits 0 when it passes, 1 on a breach
/// (printed to its stderr) and 2 when it panics.
struct RealFork;

impl Forker for RealFork {
    fn run_in_child(&self, check: &mut dyn FnMut() -> Result<(), Breach>) -> ChildEnd {
        // SAFETY: the child runs `check` and leaves by `_exit`, running none of the parent's
        // destructors.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return ChildEnd::Other;
        }
        if pid == 0 {
            let code = match catch_unwind(AssertUnwindSafe(&mut *check)) {
                Ok(Ok(())) => 0,
                Ok(Err(breach)) => {
                    let _ = writeln!(io::stderr(), "in the forked child: {breach}");
                    1
                }
                Err(_) => 2,
            };
            // SAFETY: ends the child at once, without the parent's destructors.
            unsafe { libc::_exit(code) };
        }
        let mut status = 0;
        // SAFETY: `status` is a writable int, and `pid` is this process's child.
        if unsafe { libc::waitpid(pid, &raw mut status, 0) } != pid || !libc::WIFEXITED(status) {
            return ChildEnd::Other;
        }
        match libc::WEXITSTATUS(status) {
            0 => ChildEnd::Passed,
            1 => ChildEnd::Breached,
            2 => ChildEnd::Panicked,
            _ => ChildEnd::Other,
        }
    }
}

conformance::child_after_fork(&Host, &RealFork).expect("a child handle refuses in a forked child");
conformance::subscription_after_fork(&Host, &RealFork).expect("so does a subscription");
```

Notice that the forker decides only *how* to fork and report; what to check in the child is the
case's.

**The seam from a simulator's side.** A function any simulator can be handed, which runs the
simulator-only case and checks that a failing run replays from its printed schedule.

```rust
use worldports::{
    World,
    conformance::{self, Breach, Program, Schedule, Simulator},
};

/// Checks a simulator: two of the contract's simulator-only cases, and that a run of `program`
/// replays from its printed schedule, whether it passed or failed.
fn check_simulator<S: Simulator>(sim: &S, program: Program<S::World>, input: &str) -> Result<(), Breach> {
    conformance::threads_sim_cached_wait(sim)?;
    conformance::sim_replay(sim)?;
    let end = sim.run(7, program, input);
    let printed = end.schedule().to_string(); // what a report carries
    let read: Schedule = printed.parse().expect("a printed schedule reads back");
    assert_eq!(sim.replay(&read, program, input), end, "a replay ends as the run did");
    Ok(())
}

/// A program to hand it: answers the SPX level it was given, as text.
fn echo_level<W: World>(_w: W, input: &str) -> Result<String, Breach> {
    Ok(format!("SPX {input}"))
}

// A simulator's test then calls `check_simulator(&my_sim, Program::new(echo_level), "5912.25")`.
let program: Program<worldports_host::Parts> = Program::new(echo_level);
assert_eq!(program.call(worldports_host::parts! {}, "5912.25").ok().as_deref(), Some("SPX 5912.25"));

let schedule = Schedule::new(vec![0x5f, 0x00, 0xa1]);
assert_eq!(schedule.to_string(), "5f00a1");
assert_eq!("5f00a1".parse::<Schedule>(), Ok(schedule));
```

Notice that nothing here names a particular simulator: the seam is what lets the contract's cases
check one it has never seen.

-----

## 5. Guarantees and limits

**worldports promises:**

- Every case reaches the world only through the contract (no implementation, no `unsafe`), so a
  simulator in another workspace runs it on its own world.
- `Host` and `parts! {}` pass every case in the repository's own tests, and the `outside` world
  passes the cases it serves: the files' round trip, a missing file and a rename, randomness, a
  re-entrant cached cell, a cell per world, and the ring's refusals (`push_hands_back`,
  `ring_foreign_claim`).
- A case's timing is read on the world's clock, so it checks a world on simulated time as well as
  real time.
- A breach names the case and the call, and says in words what the world answered.

**It does not:**

- Prove a world correct. A case checks one rule on the inputs it chose; a world can pass every
  case and still answer wrongly elsewhere.
- Run a case for a part the world does not serve: that is a `Setup` breach, which the caller skips.
- Fork for you, or isolate the signal and fork cases from the rest of a test process.
- Check a simulator's own scheduling beyond its seam and its eight simulator-only cases; more
  simulator-only cases are planned for a later release.

-----

## 6. Checklist

- Every double in your tests is run through the cases for its part, on the world your tests
  use it in.
- A `Setup` breach is treated as "this world does not serve the part", never as a pass.
- The signal and fork cases run in a process of their own (nextest, or a separate binary).
- A part that never blocks says so with `impl<T: Threads> Scheduled<T> for ..`, and one that
  blocks in the kernel is scheduled only by real threads.
- A forker's child ends with `_exit`, and reports its breach on its own standard error.
- A simulator implements `Simulator`, passes the eight simulator-only cases, and replays a
  failing run from the schedule its report prints.
- When worldports is upgraded, the new cases are added to the suite: the cases grow with the
  contract.

-----

## 7. Further reading

- docs.rs: [`conformance`](https://docs.rs/worldports/0.3.0/worldports/conformance/index.html),
  [`Breach`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.Breach.html),
  [`Forker`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Forker.html),
  [`ChildEnd`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.ChildEnd.html),
  [`Simulator`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Simulator.html),
  [`RunEnd`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.RunEnd.html),
  [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html),
  [`Scheduled`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html),
  [`parts!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.parts.html).
- The repository: the conformance tests of `Host`, `parts! {}` and the `outside` world in
  `tests/world/world-tests/world/conformance.rs`, and the `outside` world itself in
  `tests/world/fixtures/outside`.
- In this guide: [01 Worlds and their parts](01-worlds.md) for `parts!` and the stand-ins;
  [15 Simulation](15-simulation.md) for schedules, seeds and replay; [16 Fork](16-fork.md) for
  what the fork cases check; [12 Staying in the world](12-staying-in-the-world.md) for the trap
  that ends a run `Stopped`.
- [nextest](https://nexte.st), the test runner that gives each test a process of its own.
