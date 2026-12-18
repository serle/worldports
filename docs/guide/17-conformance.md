# Conformance: writing a world, and proving it keeps the contract

Every trait in worldports is open: a test double can replace one part, and a simulator can
implement the whole world. This chapter is about doing that and knowing it is right. It covers
writing one part or a whole world, the **conformance cases** in
[`worldports::conformance`](https://docs.rs/worldports/0.3.0/worldports/conformance/index.html)
that check a world's answers against the contract, the list the suite keeps of them, the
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

**What there is to answer** is data in the contract crate.
[`Part`](https://docs.rs/worldports/0.3.0/worldports/enum.Part.html) names the eleven parts,
and `Part::OS.methods()` lists every method of the part's trait: its name, its entry name
(`os.poll_by`, the name the sites, the catalogue and a breach use), and what the trait gives it
when a world leaves it out. That is one of three: `Required` (nothing: the world writes it),
`Unsupported` (the default that refuses, so the world does not serve the call) or `Provided` (a
body that answers, mostly from the part's other methods). `method.facts()` is the catalogue's
row for the call, where it has one: its failures, whether it may wait. A simulator's lint reads
the list to find the calls its own part forgot:

```rust
use worldports::{MethodBody, Part, PartMethod};

/// The `Fs` calls this world's files part writes out.
const ANSWERED: &[&str] = &["fs.read", "fs.write", "fs.metadata", "fs.remove_file", "fs.create_dir_all"];

let left_out: Vec<&str> = Part::FS
    .methods()
    .iter()
    .filter(|m| m.body() == MethodBody::Unsupported && !ANSWERED.contains(&m.entry()))
    .map(PartMethod::entry)
    .collect();
assert!(left_out.contains(&"fs.rename_at"));
assert!(!left_out.contains(&"fs.read_to_string")); // provided: it reads through `fs.read`
```

`method.takes_deadline()` says whether the method takes a deadline, read from its signature
(today, the methods named `…_by` and `clock.sleep_by_async`), so a lint that holds every timed
wait to the world's own clock does not go by the name.

A world answers more than its parts' calls: `World` itself has methods (the cells, the site
hooks, the endpoints), and so has what a part hands out (a mapping's `zero`, a fork guard's
`is_forked`, an atomic's `load`). `Resource` lists those traits and `resource.methods()` their
methods, as rows of the same kind, each named `<resource>.<method>`:

```rust
use worldports::{Part, Resource, ResourceMethod};

assert_eq!(Resource::MAPPING.part(), Some(Part::OS)); // `Os` hands it out
let names: Vec<&str> = Resource::FORK_GUARD.methods().iter().map(ResourceMethod::entry).collect();
assert_eq!(names, ["fork_guard.is_forked", "fork_guard.check", "fork_guard.assert"]);
// Every method a world answers that is no part's call, for a lint to hold to a test.
let all = Resource::ALL.iter().flat_map(|resource| resource.methods());
assert!(all.clone().any(|m| m.entry() == "world.cached_by" && m.takes_deadline()));
assert!(all.count() > 100);
```

A resource's entry name is for tools only: no kernel is told of a resource's method, and no
site names one. Between them the two tables hold every method of every public trait a world
writes; the traits a program or a library writes (`Port`, `LibraryCall`), the sealed ones and
the markers have no rows, and a check names each with its reason.

The rows are generated from the traits' source (`cargo xtask part-table`), and the repository's
checks fail when a trait and its rows differ, so the lists are the release's own.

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
| loader | `loader_set_missing_member` |
| system calls | `process_identity`, `eventfd_counter`, `futex_deadline`, `poll_shape`, `poller_level_and_edge`, `setfl_keeps_nonblocking` |
| network | `loopback_stream`, `connect_refused`, `orderly_close`, `datagram_truncation`, `stream_fds_reads`, `net_nothing_yet_is_none` |
| threads and cells | `threads_spawn_join`, `threads_join_deadline`, `threads_lock_deadline`, `threads_condvar`, `threads_cached_look` |
| processes | `child_status`, `wait_deadline`, `missing_program`, `pipe_round_trip`, `pipe_broken`, `readable_on_exit` |
| signals | `subscribe_and_raise`, `signals_coalesce`, `no_cross_delivery`, `refused_signals`, `signal_child` |
| ring | `push_hands_back`, `ring_enter_deadline`, `ring_cancel`, `ring_foreign_claim` |
| fork (with a `Forker`) | `threads_fork_guarded`, `child_after_fork`, `subscription_after_fork`, `ring_forked`, `threads_cached_fork` |
| simulator only | `threads_sim_cached_wait`, `threads_sim_deadlock`, `sim_replay`, `sim_bounded_report`, `sim_trap_answers`, `sim_trap`, `sim_inputs_replay`, `sim_trap_fault`, `threads_sim_cycle_backoff`, `threads_sim_lost_wake_timeout`, `threads_sim_spin_fair`, `threads_sim_blocked_outside`, `threads_sim_event`, `threads_sim_handshake`, `threads_sim_tas_spinner`, `threads_sim_second_look`, `threads_sim_livelock`, `threads_sim_fork_refused` |

The timing cases read every time on **the world's own clock**, and they need that clock to move
while the case's thread waits: each waits for a deadline 40 ms ahead with nothing to wake it.
Real time moves by itself. A simulator that runs one thread at a time moves its clock when every
thread is blocked. A clock moved by hand (`ManualClock`) moves only when another thread advances
it while the case waits; with nothing moving it, a timing case never returns. A world whose
clock only the calling thread may move does not run them. The cases are `sleep_by_deadline`,
`futex_deadline`, `spin_deadline`, `threads_barrier`, `threads_condvar_retake_deadline`,
`threads_join_deadline`, `threads_join_tls_destructor`, `threads_lock_deadline` and
`threads_park_deadline`, and every other case that calls a `_by` form with nothing to do: the
list marks each (`ListedCase::waits`, section 3d). A `_by` call must answer "nothing yet" no
sooner than its deadline, and soon after it (the cases allow 2 s of scheduling delay); a plain call must
answer at once, checked on a descriptor made blocking first, so a world that passes the
descriptor's own blocking flags through is caught.

A case answers `Ok(())`, or the first rule it saw broken, as a `Breach`:

```text
   Breach::Setup  { case, call, source }   a call the case needed failed, so the rule was
                                           never reached. A world that does not serve the
                                           call lands here, with its own `Unsupported`, and
                                           `breach.is_unserved()` is true.

   Breach::Answer { case, call, what }     the call answered other than the contract says:
                                           "random_fills: `random.fill` answered the same 4 KiB twice"

   Breach::Child  { case, end }            the check run in a forked child did not pass
```

`breach.case()` and `breach.call()` read the first two fields for a report. The difference
between `Setup` and `Answer` is what tells "this world does not do processes" apart from "this
world does processes wrongly".

**Unserved** means a call the world leaves to a stand-in or to the contract's default, which
answer `Unsupported`. Every answer a case reads is looked at for that refusal first, whichever
call it is: the first call to a part, or one call a part leaves out (`Fs::rename_at`, say, in a
files part that serves the rest). `breach.is_unserved()` asks for exactly this, a `Setup` whose
call answered `Unsupported`. No rule of the contract asks for `Unsupported`, so a world that
serves a call and answers `Unsupported` by mistake is read as not serving it: the list of what
a world means to serve is the caller's, and catches that.

Two answers do not carry it. A check that runs in a forked child reports through the child's
exit status, so a call unserved only there is a `Breach::Child`. And a call whose answer a case
never reads (the removal of its own files) changes nothing.

Three checks keep their own error types when called by name, because what they compare is
richer than one answer:
`loader_coherence` (a `Loader`'s answers about one link map agree with each other),
`loader_set_coherence` (the members of a set a loader opened are in the process and in the link
map) and
`fds_truncation` (a network part's cut `recv_fds` hands back descriptors of the world's own type).
The list runs all three as well (section 3d), and reports each as a `Breach`: a coherence rule
broken is `Breach::Incoherent { case, source }`, which carries the rule's number and names no
one call.

### 3d. Running them: the list, and what a world declares

The suite lists its own cases, so a caller names none of them.
[`conformance::cases::<W>()`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.cases.html)
is every case that takes only the world, `conformance::fork_cases::<W>()` the ones that fork,
and `conformance::probe_cases::<W>()` the two that look at something the caller makes (below).
`conformance::link_cases::<W>()` is the `AF_XDP` cases that move frames over a link: they take two
ends of a link and the caller's way to steer a queue to a socket (`Served::xdp_link`), and are
reported as not run without one ([19](19-af-xdp.md)).
Each is a
[`ListedCase`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.ListedCase.html),
which says what the case needs before it is run:

| Method | What it says |
|---|---|
| `name()` | the case's name: `rename_noreplace` |
| `requires()` | the calls it cannot do without, by entry name (`fs.rename_at`): the calls that can fail and whose answers it reads. Each is a row of section 3b's table of methods |
| `exercises()` | every call it makes: the ones it requires, and with them the calls that cannot fail (`threads.lock`) and the ones whose answers it does not read (the removal of its files) |
| `needs()` | the parts of the calls it requires: `Part::FS`, `Part::RANDOM` |
| `waits()` | whether it needs the world's clock to move while its thread waits (section 3c) |
| `forks()` | whether it forks, and so is run with `run_forked(w, forker)` |
| `takes_probe()` | whether it looks at something the caller makes, and so is run through a `Served` that holds it |
| `needs_own_process()` | whether it raises signals in the process or forks it |
| `run(w)` | runs it: `Ok(())` or the breach |

A world that serves the whole contract loops over the list. A world that serves a subset
**declares** the subset, once, as a
[`Served`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Served.html), and
`served.check(&w)` runs the whole list against the declaration:

```text
   Served {                                  for each listed case
     parts:  [CLOCK, FS, RANDOM, THREADS],   ─────────────────────────────────────────────
     except: ["fs.rename_at"],               can the caller run it?   no ─► NotRun(why)
     clock_moves: false,                       (waits on a still clock, needs its own
     own_process: false,                        process, forks with no forker, takes
     forker: None,                              a probe the caller did not give)
     loader_probe: None,                     run it, then compare with the declaration:
     loader_set: None,
   }
                                              declared   the case        outcome
                                              ────────   ─────────────   ──────────────────
                                              served     passed          Passed
                                              unserved   unserved        Unserved(breach)
                                              served     unserved        LeftOut(breach)   ✗
                                              unserved   passed          ServedAfterAll    ✗
                                              either     another breach  Breached(breach)  ✗
```

A case is *declared served* when every part it needs is in `parts` and none of the calls it
requires is in `except`. The case is run either way. That is what keeps the declaration honest: a call the
world forgot shows as `LeftOut`, and a declaration the world has outgrown shows as
`ServedAfterAll`. The
[`Report`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Report.html) holds
every case's outcome; `report.is_clean()` is true when none is one of the three failures, and
the report prints its counts and a line for each failure.

Because the list is the suite's, a release that adds a case changes nothing in the caller: the
new case is run, or reported as unserved, the next time the test runs.

**The cases that take a probe.** Two cases check a loader on something only the caller can
make: `loader_coherence` on a library the world's loader holds and a symbol that library
defines, and `loader_set_coherence` on a set of libraries the loader opened. Which library a
world has is the world's to say, so the caller puts a `LoaderProbe` in `served.loader_probe` and
a `LoaderSet` in `served.loader_set`. A case whose probe is missing is in the report as
`NotRun(NoLoaderProbe)` or `NotRun(NoLoaderSet)`: not run, and never left out.

**A case that needs a bound.** `descriptor_crossing` checks a descriptor lent to a library,
given away and adopted again ([11](11-calls.md), section 3i). It takes a world with the bound
`ShareFds`, which a world may lack, so it is in no list: a world whose resources have the two
traits calls it by name. A simulated world passes it on refusals alone (it lends nothing, gives
nothing away, and hands back the resource it refused); a world over the kernel passes it on the
real descriptor, adopted back with its number and its close-on-exec flag unchanged.

**Which case covers a call.** `requires()` is short on purpose: it is what decides "unserved".
A world that serves a call wants the other question answered, which case makes the call at all,
and that is `exercises()`. It is a measurement: each case was run on the reference parts over a
kernel that notes every call it is told of, with a threads part and an environment that note
their own methods, and the repository's tests fail when a run and the list differ.
`ListedCase::exercising(method)` goes from a row of the method table to the cases that make it:

```rust
use worldports::{PartMethod, World, conformance::ListedCase};

/// The cases of the suite that make the call `entry`: what a world's lint credits a served
/// call to, in place of a list of case names kept by hand.
fn covering<W: World>(entry: &str) -> Vec<&'static str> {
    let method = PartMethod::of_entry(entry).expect("a method of a part");
    ListedCase::<W>::exercising(method).map(|case| case.name()).collect()
}
```

`covering::<W>("os.page_size")` is `["os_page_size", "udmabuf_over_memfd",
"xdp_umem_over_takes_the_mapping"]`, though the call cannot fail and so is in
no case's `requires()`. Three kinds of call are in no case's `exercises()`: a method that tells
a kernel nothing and is no method of `Threads` or `Env` (`fs.reader`, `os.fork_guard`), which
the measurement cannot see; a resource's method; and a call made only in a forked child. Of the
324 methods of the parts, 160 are made by some case. The repository's tests name the other 164,
each with the reason, and fail when that list goes stale.

Each case is still a plain function (`conformance::fs_round_trip(&w)`), and a test per case, made
by a small macro, gives a finer report. The repository's own tests do both, and one test checks
that the macro's cases and the list are the same ones. Two groups need care either way:

- **The signal cases change the process's signal dispositions,** for the rest of the process
  (chapter [07](07-processes-signals.md)), and the **fork cases fork it.** Run them in a process of
  their own. Under [nextest](https://nexte.st), which runs each test in its own process, that is
  every test, and the caller says so with `own_process: true`; under `cargo test`, which runs
  tests as threads of one process, leave it `false` and they are reported as not run.
- **The cases need what they test.** `child_status` runs `sh`; the network cases use the loopback
  interface.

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
or `Crashed` with the signal that killed it, a `SIGKILL` from outside the run included. A
schedule prints as hex and reads back from it, so a report carries everything needed to replay a
failure.

The contract ships eighteen simulator-only cases (the last row of the table in section 3c;
chapter [15](15-simulation.md), section 3f, says what each checks). Between them they reach every
`RunEnd` variant, the input, both bounds, replay, the names a trap gives a stopped call, and the
rules for waits, spins and the moves of simulated time. A simulator implements `Simulator` and
passes itself to each.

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
assert!(breach.is_unserved());
```

Notice that this is the answer to expect from a stand-in: a world without processes does not
fail the processes cases, it is told they are unserved.

**The whole list, against what a world declares.** The first function is the test of a world
that serves everything. The second is the test of a world that serves a subset and whose clock
the test moves by hand. Neither names a case.

```rust,no_run
use worldports::{Part, World, conformance::{Forker, Served}};

/// A whole world, in a process of its own (nextest), with the caller's way to fork.
fn passes_everything<W: World>(w: &W, forker: &dyn Forker) {
    let served = Served { own_process: true, forker: Some(forker), ..Served::everything() };
    let report = served.check(w);
    assert!(report.is_clean(), "{report}");
}

/// A world with a clock, files, randomness and threads, and no `Fs::rename_at`.
fn passes_what_it_serves<W: World>(w: &W) {
    let served = Served {
        except: &["fs.rename_at"],
        clock_moves: false,
        ..Served::parts(&[Part::CLOCK, Part::FS, Part::RANDOM, Part::THREADS])
    };
    let report = served.check(w);
    assert!(report.is_clean(), "{report}");
    println!("{report}"); // "125 cases: 20 passed, 55 unserved as declared, 50 not run, 0 failed"
}
```

The same comparison for one case at a time, on a world without processes:

```rust
use worldports::{NoProcesses, Part, conformance::{ListedCase, Outcome, Served}};
use worldports_host::parts;

let w = parts! { processes: NoProcesses };
let case = ListedCase::named("missing_program").expect("a listed case");
assert_eq!(case.requires(), ["processes.spawn"]);
assert_eq!(case.needs().collect::<Vec<_>>(), [Part::PROCESSES]);

// Declared honestly: every part but processes.
let parts: Vec<Part> = Part::ALL.into_iter().filter(|part| *part != Part::PROCESSES).collect();
assert!(matches!(Served::parts(&parts).outcome(&w, &case), Outcome::Unserved(_)));

// Declared as serving everything: the missing call is a failure, and it is named.
let outcome = Served::everything().outcome(&w, &case);
assert!(outcome.is_failure());
assert_eq!(outcome.to_string(), "LEFT OUT, though declared served: missing_program: setting up, `processes.spawn` failed: unsupported");
```

Notice that the declaration is data the world's author writes once, and that both ways of being
wrong about it are failures: nothing is skipped by a list that has gone stale.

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
  real time, as long as that clock moves while the case waits (section 3c). The repository runs
  every case that waits on a `ManualClock` moved from another thread at half the pace of real
  time, and the whole list on one moved at real pace.
- A breach names the case and the call, and says in words what the world answered.

**It does not:**

- Prove a world correct. A case checks one rule on the inputs it chose; a world can pass every
  case and still answer wrongly elsewhere.
- Pass a case for a part the world does not serve: that is the unserved breach, which
  `Served::check` expects where the world declared it and fails where it did not.
- List the simulator-only cases, the library-call cases or the cases on two worlds: a caller
  that has what they take calls them by name.
- Fork for you, or isolate the signal and fork cases from the rest of a test process.
- Check a simulator's own scheduling beyond its seam and the simulator-only cases. No case yet
  covers a delivered signal, a seeded random stream, or a loop that watches a deadline of its own
  by reading the clock.

-----

## 6. Checklist

- Every double in your tests is run through the cases for its part, on the world your tests
  use it in.
- A breach for which `is_unserved()` holds is treated as "this world does not serve the call",
  never as a pass; any other breach is a rule the world broke.
- The signal and fork cases run in a process of their own (nextest, or a separate binary).
- A part that never blocks says so with `impl<T: Threads> Scheduled<T> for ..`, and one that
  blocks in the kernel is scheduled only by real threads.
- A forker's child ends with `_exit`, and reports its breach on its own standard error.
- A simulator implements `Simulator`, passes the simulator-only cases, and replays a
  failing run from the schedule its report prints.
- A world's test runs the list (`Served::check`, or a loop over `conformance::cases`), so a new
  release's cases are run without a change: the cases grow with the contract.
- A world that serves a subset declares it in one `Served`, and asserts the report is clean.

-----

## 7. Further reading

- docs.rs: [`conformance`](https://docs.rs/worldports/0.3.0/worldports/conformance/index.html),
  [`Breach`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.Breach.html),
  [`cases`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.cases.html),
  [`ListedCase`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.ListedCase.html),
  [`Served`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Served.html),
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
