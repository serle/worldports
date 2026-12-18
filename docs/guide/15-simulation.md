# Simulation and the scheduler: choosing the order threads run in

This chapter explains what a simulated world does with a program's threads, and what worldports
gives a simulator to do it with. worldports does not ship a simulator; it ships the contract one
needs: where the scheduling points are, the world types that make them, a thread-local hook for
the code every world shares, a compile-time check that a world's parts can all be scheduled, and
a seam (`Simulator`, `Program`, `RunEnd`, `Schedule`) through which the conformance suite checks
a simulator. It ends with what a simulator cannot see. Chapter [13](13-threads.md) introduced the
threads, locks and atomics this chapter schedules. Read chapter [14](14-cells.md) (cells) first:
this chapter's table of scheduling points and its examples use the cells' vocabulary, which the
box in section 2 summarises.

-----

## 1. The problem

Two threads that share memory run *at the same time*: on a real machine their steps happen in
an order decided by the cores, the caches and the kernel's scheduler. An **interleaving** is one
such order, the sequence in which the steps of all the threads actually happened. A program with
two threads of three steps each already has twenty possible interleavings; a real one has more
than anyone could list.

Most interleavings are fine. A **race** is a bug that only some of them show. Here is a common
shape, a **lost wake**. An order book has an event queue: a worker thread pushes events onto it
and wakes any waiter, and a waiter thread sleeps until there is an event to handle:

```text
  waiter                                   worker
  ------                                   ------
  1. look at the queue: empty
                                           2. push "order 7 filled" onto the queue
                                           3. any waiter asleep? not yet: no wake sent
  4. sleep until woken
     ... sleeps to its deadline, though the event was pushed at step 2
```

Every step is correct on its own. The bug is the window between steps 1 and 4: if the worker
runs exactly there, the wake is lost. On a real machine the window is two instructions wide and
the bug shows once in a million runs. The test passes on every developer's laptop, then fails in
CI once a week, and nobody can make it fail again to see why.

Two things are missing: a way to **choose** the interleaving on purpose, so a test can try many
of them quickly, and a way to **repeat** one, so the failing run can be studied.

-----

## 2. The idea

A **simulator** runs the program's threads (real OS threads) but lets **only one run at a
time**. The right to run is a **token**. A thread keeps the token until it reaches a
**scheduling point**: a call where the order could matter, such as an atomic operation, a lock,
or a clock read. There the simulator chooses which thread runs next, and the choice comes from a
**seed**, a number that drives a deterministic random generator. The simulator writes each
choice down; the list of choices is the run's **schedule**. A **replay** feeds the same schedule
back, so the same program makes the same choices and fails in the same place.

```text
  seed 42 ──► chooser ──► choices: A B B A B A ...  ──► recorded as the run's Schedule

  thread A  ██▌·············██▌·······██▌·····      ██ running   ▌ a scheduling point
  thread B  ···██▌██▌·········· ██▌······ ██▌··      ·· waiting for the token
            ▲   ▲  ▲       ▲      ▲
            at each point the chooser picks who holds the token next

  replay(schedule) ──► the same choices ──► the same interleaving ──► the same failure
```

An analogy: a panel discussion with one microphone. Only the speaker holding it is heard; at the
end of each sentence the moderator rolls a die to choose who speaks next, and writes the roll
down. A different seed is a different discussion; the written rolls replay one exactly. The
precise statement is the one above: switches happen only at scheduling points, chosen from the
seed, and recorded.

With the lost wake above, a seeded chooser that switches at step 1's look at the queue will,
within a few dozen seeds, run the worker at exactly the wrong moment. The report names the seed and
prints the schedule, and the replay fails every time.

### The scheduling points

A **scheduling point** is a world call at which a world may switch which thread runs. On `Host`
it costs nothing; in a simulator it is where the next thread is chosen.

```text
   cells, in one paragraph (chapter 14 has the full story)

   a cell is a `static WorldCell<T>`: a slot for a value made at most once per world.
   w.cached(&CELL, init)   the first caller *claims* the cell (marks it "being made") and
                           runs `init`; the cell is then *marked* done, and every later
                           caller gets the same value without running anything
   w.install(&CELL, v)     puts a value in the cell directly, without an `init`
   Cells<PerProcess>       the process's cells, shared by every world in the process
   Cells<PerWorld>         a world's own cells, which a simulated world keeps apart
```

| A scheduling point | Not a scheduling point |
|---|---|
| every call of the `Threads` part, and a mutex guard's drop | plain memory reads and writes |
| every operation on a world atomic (`AtomicOf<W, V>` and its kin), failed compare-exchanges included | a draw from a random stream already in the program's memory |
| `futex_wait_by`, `futex_wake`, and the spins | a `cached` that finds its value already made |
| `Clock::now` and the cycle counter reads | the `Debug` and `Display` of a world value |
| every wait with a deadline, and every plain call that *can* answer "nothing yet" | |
| `cached` when it claims a cell or answers `None`, the end of an `init`, every `install` | |

The right column has reasons. A finished cell's value never changes again, so a switch there
could not be observed, and a hot caller pays nothing. Formatting runs inside std's own locks
(`println!` holds standard output's lock while a `Display` runs), and a switch there could hand
the token to a thread that then blocks on that lock, outside any scheduler.

A **spin point** is a scheduling point that only a waiting loop makes: `spin_hint`, one pass of a
spin, and `yield_now`. A simulator uses spin points to tell a thread that is waiting from one
that is working, so a spinner cannot starve the thread it waits for. A clock read is a scheduling
point but not a spin point: code reads the clock to stamp its work far more often than it loops
on it.

-----

## 3. How worldports does it

### 3a. Two routes to the scheduler

Code reaches the scheduler by one of two routes, depending on whether it knows its world's type.

```text
  Does the code know the world's type (is it generic over W: World)?
     │
     ├─ yes ── it names its shared memory as the world's types:
     │           AtomicOf<W, V> = <W::Threads as Threads>::Atomic<V>
     │           MutexOf<W, T>  = <W::Threads as Threads>::Mutex<T>
     │         a simulator's own Threads makes each operation a point.
     │         On Host the types are std's: zero cost, no hook read.
     │
     └─ no ─── it is shared by every world (the process's cells, ManualClock),
               written once, knowing no simulator:
               it asks the thread-local hook, scheduler(), and calls point / block /
               advanced on it. On Host there is no hook: one thread-local load, None.
```

*Why both exist.* The world types are the cheap route: they are resolved at compile time, so on
`Host` an `AtomicOf<W, u64>` is an `AtomicU64` and nothing is checked at run time (chapter
[13](13-threads.md) section 3e). But some code cannot take the simulator's type as a parameter.
`ManualClock` is one concrete type, used under real threads and under any simulator alike; the
cells' algorithm lives in the contract crate, which knows no simulator. That code asks a hook the
simulator installs on each thread it runs. The hook is a constant-initialised thread-local with
no destructor, so reading it is one load, and it is never gone, even inside another
thread-local's destructor.

### 3b. The hook: `Scheduler`

[`Scheduler`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduler.html) is a simulator's scheduler as one thread sees it. It has five methods; the last two
have default bodies that do nothing.

| Method | Called when | What the scheduler does |
|---|---|---|
| `point(&self)` | the code reaches a scheduling point | may run other threads before it returns |
| `block(&self, until: Timestamp, ready: &dyn Fn() -> bool)` | the thread must wait for a condition another thread will make true; `until` is its deadline on the hand-moved clock | blocks this thread, runs others, and returns once `ready()` holds |
| `advanced(&self, to)` | a hand-moved clock moved | each thread blocked in `block` evaluates its `ready` again |
| `init_began(&self, cell: CellId)` | this thread has just claimed a cell and is about to run its `init` | records "this thread is making `cell`" |
| `init_ended(&self, cell: CellId)` | that `init` ended: the cell is done, or empty again because `init` panicked | forgets the record |

The last two serve a simulator that keeps a **wait-for graph**: a graph with one node per thread
and an edge from A to B when A waits for something only B can do. A cycle in it is a deadlock,
which the simulator can then report by naming the threads. A thread blocked in `cached_by` waits
on the cell's state word through the world's `futex_wait_by`, and the word alone does not say who
is making the value. `init_began` says it: until `init_ended`, a wait on that cell is an edge to
this thread. So two `init`s that each wait for the other's cell form a cycle the simulator can
name. The cell is named by a
[`CellId`](https://docs.rs/worldports/0.3.0/worldports/struct.CellId.html): the address of its
state word (`word_addr()`, the same address the futex wait receives) and the type of its value
(`value_type()`, for a report). Two ids are equal when they name one word. Neither call makes a
scheduling point, and `init_ended` runs on the unwinding path too, so it must not panic.

[`set_scheduler`](https://docs.rs/worldports/0.3.0/worldports/fn.set_scheduler.html) installs a hook on the calling thread and returns the one it replaced, which a
simulator restores at a run's end; [`scheduler`](https://docs.rs/worldports/0.3.0/worldports/fn.scheduler.html) reads it, `None` on every `Host` thread.

Two details carry reasons. `block` takes **no deadline**: the deadline it serves is a
hand-moved clock's, which only the program moves, so the scheduler re-evaluates `ready` after
each `advanced` rather than watching a time. And the scheduler evaluates `ready` **only on the
blocked thread**, so the closure need not be `Sync`.

Who calls the hook today:

- **The cells** ([14](14-cells.md)) call `point` when a look claims a cell, when a look answers
  `None`, when an `init` ends, and on every `install`; and `init_began` right after a claim,
  `init_ended` right after the cell's word moves and before its waiters are woken.
- **`ManualClock`** ([03](03-time.md)) calls `point` in `now`, blocks in `sleep_by`, and wakes
  the sleepers in `advance`, as the next section shows.

### 3c. `ManualClock` under a hook

A [`ManualClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.ManualClock.html) is a clock that moves only when the program says so: `advance` and
`advance_to`. Without a hook it waits on its own condition variable. With one:

- **`now` is a scheduling point**, so other threads interleave with code that stamps its work;
- **`sleep_by(deadline)` blocks in the scheduler**, on the condition "the clock has reached the
  deadline", not on the clock's own condition variable (which the scheduler could not see);
- the clock **keeps the hook of each thread sleeping in it**, so **`advance` calls `advanced`**
  on each kept hook, even when the thread that advances has no hook of its own (a test harness).

```text
  thread S (hook installed)                  thread T (any thread)
  -------------------------                  ---------------------
  clock.sleep_by(t0 + 5 s)
    keeps S's hook in the clock
    hook.block(t0 + 5 s, || clock.now >= t0 + 5 s)
      ready? no: S blocked, others run
                                             clock.advance(2 s)    now = t0 + 2 s
                                               hook.advanced(t)
      ready? no: S stays blocked
                                             clock.advance(3 s)    now = t0 + 5 s
                                               hook.advanced(t)
      ready? yes: block returns
    gives the hook back
  sleep_by returns
```

A simulator **opts the clock in** with one line of its own, once it installs the hook on every
thread it runs: `impl Scheduled<SimThreads> for ManualClock {}` (the next section explains
`Scheduled`). *Why opt in, not a blanket impl for every `Threads`:* a blanket impl would also
hold for a simulated `Threads` that installs no hook, and then a sleeper would wait on the
clock's own condition variable while the thread that should advance the clock never gets the
token. The run would stop, and the compiler would have said nothing.

### 3d. Every part must be scheduled: `Scheduled`

A simulator is only correct if every point where a thread can block is one it sees. A thread
that blocks in the kernel while it holds the token stops a one-at-a-time world. So the contract
checks at compile time that every part of a world is **scheduled by** the world's `Threads`:
each of `World`'s part types carries the bound `Scheduled<Self::Threads>` ([`Scheduled`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html)).

| Part | `Scheduled` by |
|---|---|
| every `Host` part (`StdFs`, `LibcNet`, `SystemClock`, ...) | real threads (`LibcThreads`) and `NoThreads` |
| the stand-ins that never wait (`NoFs`, `NoNet`, `NoEnv`, ...) | every `Threads` |
| `NoOs` | `NoThreads` only |
| `ScheduledOs<C>` | a simulator that opts it in |
| `ManualClock` | real threads, `NoThreads`, and a simulator that opts it in |
| the process's cells, `Cells<PerProcess>` | real threads and `NoThreads` only |
| a world's own cells, `Cells<PerWorld>` | every `Threads` |
| a simulator's parts | its own `Threads` |

*Why `NoOs` is `NoThreads`' alone.* Its futex waits and spins answer at once from the word's
current value, without sleeping. With one thread that is right: nobody else could store the word.
Beside a simulated `Threads` it is wrong even though only one thread runs at a time, because
another thread runs between two turns and stores the word; a `cached_by` waiting for another
thread's `init` would answer `None` before its deadline. A simulator gives its world an `Os`
whose waits block in its scheduler: `ScheduledOs::new(clock)`, which is `NoOs` with such waits, or
one of its own. A futex wait of `ScheduledOs` ends by a wake or at its deadline, never by the
store alone, so a program that stores a word and forgets to wake is seen to hang.

A real environment part beside a simulated `Threads` is refused where the world is used. The
fourth usage example is this mistake, and here is the compiler's answer to it, from a real build
(trimmed):

```text
error[E0277]: `StdEnv` is not scheduled by `SimThreads`
   |
   = note: every part of one world must be scheduled by the world's `Threads`: a host part
           beside a simulated `Threads` (or the reverse) would block the simulator or escape it
help: `StdEnv` implements trait `Scheduled<T>`
    = note: required for `Parts<ManualClock, NoFs, StdEnv, NoOs, NoNet, _, _, NoShm, _, _, _>`
            to implement `World`
```

The same check refuses a real participant: no real child process, file or shared-memory region
can join a simulated world, because no `Host` part composes with its `Threads`. *Why refuse
rather than wait for it:* a real process acts in real time, so the schedule would depend on when
it acts, and a printed seed would no longer replay.

### 3e. A point may unwind

A simulator that decides a run cannot progress (every thread waiting, a livelock) ends it, and
the usual way is to **unwind** the stopped threads: `point` or `block` panics, and the panic
travels up through the program's frames to the run's edge. So code that calls the hook must be
ready for `point` not to return.

The rule that follows: **make a point only where an unwind leaves nothing half-done.** The cells
show how. A look makes its point *before* it records its claim and before it marks the cell, so
an unwind there leaves no mark and no claim behind; the end of an `init` makes its point *after*
the cell is marked done. And the guard that empties a cell when its `init` panics makes no point
while its thread is already panicking, since a second panic during an unwind aborts the process.

### 3f. The conformance seam: `Simulator`, `Program`, `RunEnd`, `Schedule`

A conformance case (chapter [17](17-conformance.md)) is a function generic over `W: World`. That
is enough to check a world's answers, but not to run a program under a seed or to read how a run
ended. For the cases only a simulator can pass, the `conformance` module declares the little a
simulator offers.

**The program is a plain function, and its input is text.** A simulator may run each run in a
process of its own, a fresh start of the test binary, so that nothing left over from one run
leaks into the next. A closure cannot cross into another process, because it carries captured
values the other process does not have. So the seam's program is a
[`Program<W>`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Program.html), a
wrapper over a function pointer `fn(W, &str) -> Result<String, Breach>` that captures nothing: a
simulator that starts a new process can name the same function there. What the caller wants the
program to know travels as the run's **input**, a string the simulator hands over unchanged (at
least 64 KiB of it, `longest_input()`). What the program observed comes back as text, its
**output**, or as the `Breach` it saw. `Program::new(f)` wraps a function or a closure that
captures nothing; a capturing closure does not compile.

```text
  trait Simulator
    type World: World                               a fresh world per run
    run(seed, program, input)       -> RunEnd       run the program under the seed
    replay(&schedule, program, input)-> RunEnd      run it again under a recorded schedule
    report_within()                 -> Duration     real time within which a stuck run is reported
    simulated_time_within()         -> Duration     simulated time past which a wait never ends
    longest_input()                 -> usize        the longest input a run carries (>= 64 KiB)

  enum RunEnd                        every variant carries { seed, schedule, .. }
    Finished { output }              the program answered Ok(output); every thread it started ended
    Failed   { message }             the program answered Err(breach), printed
    Panicked { payload }             a panic escaped the program, or the run aborted
    Stopped  { threads, unreplayable }
                                     the run could not progress, made a call the simulator
                                     traps, or (in a replay) departed from its schedule;
                                     each thread and its call
    Crashed  { signal, threads }     a signal the run did not handle killed it (a fault,
                                     or a SIGKILL from outside the run)
```

Every end carries its seed and schedule, read with `seed()` and `schedule()`, so a case can
check that a run that *passed* also replays: `sim.replay(end.schedule(), program, input) == end`.
A panic in a world thread other than the program's own is that thread's `join` answer, as on
`Host`; `Panicked` means the panic escaped the program itself.
[`panic_text`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.panic_text.html) renders
a payload as std's panic hook prints it, so every simulator words `Panicked` alike.

[`Schedule`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Schedule.html) is the
simulator's own record of its choices, opaque to the contract. It prints as lowercase hex, the
form a report carries, and reads back from it, so a failure in CI can be pasted into a replay on
a laptop; its `Debug` is one short line (its length and a digest), so `{end:?}` in a failed
assertion never prints megabytes.
[`RunEnd::Stopped`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.RunEnd.html#variant.Stopped)
lists each thread with where it was, as a
[`StoppedThread`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.StoppedThread.html)
(built with `StoppedThread::new(name, call)`), in the order the threads started, the program's
own thread first as `main`. The call is `part.call` for a world call (`threads.join_by`),
`trap.<name>` for a call the simulator's run-time trap stopped (`trap.clone3`), or `outside` for
a thread in its own code or blocked outside the world. `unreplayable` says when a store from a
thread outside the run (a test harness's thread writing a world atomic) landed at a point no
schedule records.

The contract ships eighteen simulator-only cases. The first eight exercise, between them, every
`RunEnd` variant, the input, both bounds, replay, and the trap's call names:

| Case | What it checks |
|---|---|
| [`threads_sim_cached_wait`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.threads_sim_cached_wait.html) | a thread asking for a cell another is still making waits for it and gets its value; a waiter whose deadline comes first answers `None` |
| [`threads_sim_deadlock`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.threads_sim_deadlock.html) | a cycle of joins with no deadline ends `Stopped`, naming each thread and its join; the same cycle with one deadline finishes |
| [`sim_replay`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_replay.html) | a schedule replays to the same end, for a run that stopped and one that finished |
| [`sim_bounded_report`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_bounded_report.html) | a run stuck where no world call shows it is reported within `report_within`, and the report replays |
| [`sim_trap_answers`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_trap_answers.html) | a panic escaping the program ends `Panicked` with its text; a world thread's panic is its `join` answer |
| [`sim_trap`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_trap.html) | a call around the world (a `std::thread::spawn`, `Instant::now`) ends `Stopped` in a `trap.` call; a spawn through the world passes |
| [`sim_inputs_replay`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_inputs_replay.html) | a 64 KiB input arrives whole, and the inputs a simulator controls are a function of the seed and the input |
| [`sim_trap_fault`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_trap_fault.html) | a null dereference ends `Crashed` by `SIGSEGV`, with its seed and a schedule that reads back |

The other ten are about waits and spins, and about when simulated time may move between them:

| Case | What it checks |
|---|---|
| `threads_sim_cycle_backoff` | two threads that each hold one lock and ask for the other's with a deadline both answer `None` at it, back off and complete |
| `threads_sim_lost_wake_timeout` | a park whose wake never comes answers `None` at its deadline, and the run goes on |
| `threads_sim_spin_fair` | a thread spinning for a flag does not keep the thread that sets it from running |
| `threads_sim_blocked_outside` | formatting a world value is no scheduling point: two threads that `println!` a world atomic finish |
| `threads_sim_event` | a receive with a 10 s deadline answers when its bytes come, 250 ms in: time never passes a pending event |
| `threads_sim_handshake` | a parked thread's deadline does not fire while two threads still hand a turn over by spinning |
| `threads_sim_tas_spinner` | a sleeper wakes and releases its test-and-set lock while another thread spins on it |
| `threads_sim_second_look` | a lock released to a thread that polls for it is found before a watchdog's deadline: time does not move past work no world atomic shows |
| `threads_sim_livelock` | threads spinning for ever on flags nobody sets end `Stopped`, each named with its call, and the report replays |
| `threads_sim_fork_refused` | a child started around the world, which forks, ends `Stopped` in a `trap.` call |

Each runs several seeds, and the cases whose program must finish under every interleaving run two
hundred. A run that has not returned `report_within()` plus 5 seconds after it
began aborts the process with a report, since a hung run cannot be stopped from outside and a
suite that hangs reports nothing.

-----

## 4. Usage

These examples have no simulator. Each installs a small hook by hand on one thread, as a
simulator would on every thread it runs, to show what the shared code does with it.

**Counting the points shared code makes.** A hook that only counts, installed on this thread,
over a world with a hand-moved clock:

```rust
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use worldports::{Scheduler, Timestamp, WorldCell, prelude::*, set_scheduler};
use worldports_host::{ManualClock, parts};

/// Counts the scheduling points this thread makes.
struct Points(AtomicUsize);

impl Scheduler for Points {
    fn point(&self) {
        self.0.fetch_add(1, Relaxed);
    }
    fn block(&self, _until: Timestamp, ready: &dyn Fn() -> bool) {
        while !ready() {
            self.point();
        }
    }
    fn advanced(&self, _: Timestamp) {}
}

static POINTS: Points = Points(AtomicUsize::new(0));
static LOT: WorldCell<u32> = WorldCell::new();
static TICK: WorldCell<f64> = WorldCell::new();

/// The points `f` makes on this thread.
fn points(f: impl FnOnce()) -> usize {
    let before = POINTS.0.load(Relaxed);
    f();
    POINTS.0.load(Relaxed) - before
}

let w = parts! { clock: ManualClock::at("2026-12-11T14:30:00Z") };
let previous = set_scheduler(Some(&POINTS));

assert_eq!(points(|| drop(w.clock().now())), 1, "a clock read");
assert_eq!(points(|| drop(w.cached(&LOT, || 100))), 2, "a claim, then the end of init");
assert_eq!(points(|| drop(w.cached(&LOT, || 100))), 0, "a value already made");
assert_eq!(points(|| drop(w.install(&TICK, 0.05))), 1, "an install");
assert_eq!(points(|| drop(format!("{:?}", w.clock()))), 0, "formatting");

set_scheduler(previous); // a run's end restores what was there
```

Notice the zero for a cell already made: a library's hot path that reads its cached gate pays no
hand-off, even under a simulator.

**A sleeper blocked in the hook, woken by an advance.** The least a real hook does is block a
thread until its condition holds. This one blocks on a std condition variable; a plain std
thread is the sleeper, so that the example shows the hook and nothing else.

```rust
use std::{
    sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::Duration,
};

use worldports::{Scheduler, Timestamp, prelude::*, set_scheduler};
use worldports_host::ManualClock;

/// Blocks a thread until its condition holds, re-checking it at each `advanced`.
struct Blocking {
    moved: Mutex<()>,
    changed: Condvar,
    blocked: AtomicUsize,
}

impl Scheduler for Blocking {
    fn point(&self) {}
    fn block(&self, _until: Timestamp, ready: &dyn Fn() -> bool) {
        let mut held = self.moved.lock().expect("not poisoned");
        self.blocked.fetch_add(1, SeqCst);
        while !ready() {
            held = self.changed.wait(held).expect("not poisoned");
        }
    }
    fn advanced(&self, _: Timestamp) {
        let _held = self.moved.lock().expect("not poisoned"); // no wake between a check and a wait
        self.changed.notify_all();
    }
}

static HOOK: Blocking = Blocking {
    moved: Mutex::new(()),
    changed: Condvar::new(),
    blocked: AtomicUsize::new(0),
};

let clock = ManualClock::at("2026-12-11T14:30:00Z");
let theirs = clock.clone();
let sleeper = thread::spawn(move || {
    set_scheduler(Some(&HOOK));
    theirs.sleep_by(Timestamp::ZERO + Duration::from_secs(5));
    theirs.now()
});
while HOOK.blocked.load(SeqCst) == 0 {
    thread::yield_now(); // until the sleeper is blocked in the hook
}

clock.advance(Duration::from_secs(2)); // advanced: re-checked, still short of its deadline
assert!(!sleeper.is_finished());
clock.advance(Duration::from_secs(3)); // advanced: the deadline is reached
assert_eq!(sleeper.join().expect("no panic"), Timestamp::ZERO + Duration::from_secs(5));
```

Notice that the thread that advances has no hook: the clock kept the sleeper's, and called its
`advanced`.

**The seam, with a simulator that schedules nothing.** A `Simulator` whose runs are a plain
thread each still offers the seam: a program and its input, how a run ended, its printed
schedule, and a replay.

```rust
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    thread,
    time::Duration,
};

use worldports::{
    World,
    conformance::{Breach, Program, RunEnd, Schedule, Simulator, panic_text},
};
use worldports_host::{Parts, parts};

/// Runs each program on a thread of its own in a fresh world; its "schedule" is the seed.
struct Unscheduled;

impl Simulator for Unscheduled {
    type World = Parts;

    fn run(&self, seed: u64, program: Program<Parts>, input: &str) -> RunEnd {
        let schedule = Schedule::new(seed.to_be_bytes().to_vec());
        let input = input.to_owned();
        let ran = thread::spawn(move || catch_unwind(AssertUnwindSafe(|| program.call(parts! {}, &input))))
            .join()
            .expect("the run's thread catches its panic");
        match ran {
            Ok(Ok(output)) => RunEnd::Finished { seed, schedule, output },
            Ok(Err(breach)) => RunEnd::Failed { seed, schedule, message: breach.to_string() },
            Err(payload) => RunEnd::Panicked { seed, schedule, payload: panic_text(&*payload) },
        }
    }

    fn replay(&self, schedule: &Schedule, program: Program<Parts>, input: &str) -> RunEnd {
        let seed = schedule.as_bytes().try_into().map_or(0, u64::from_be_bytes);
        self.run(seed, program, input)
    }

    fn report_within(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn simulated_time_within(&self) -> Duration {
        Duration::from_secs(3600)
    }
}

/// Reads an SPX level from its input, and refuses a crossed book.
fn check_level<W: World>(_w: W, input: &str) -> Result<String, Breach> {
    let level: f64 = input.parse().expect("the caller sends a level");
    assert!(level > 0.0, "SPX book crossed");
    Ok(format!("level {level}"))
}

let program = Program::new(check_level::<Parts>);
let end = Unscheduled.run(42, program, "5912.25");
assert!(matches!(&end, RunEnd::Finished { output, .. } if output == "level 5912.25"));
assert_eq!(Unscheduled.replay(end.schedule(), program, "5912.25"), end); // a passing run replays too

let end = Unscheduled.run(42, program, "-1");
let RunEnd::Panicked { seed: 42, schedule, payload } = &end else {
    panic!("{end:?}");
};
assert_eq!(payload, "SPX book crossed");

let printed = schedule.to_string(); // what a report carries
assert_eq!(printed, "000000000000002a");
let read: Schedule = printed.parse().expect("a printed schedule reads back");
assert_eq!(Unscheduled.replay(&read, program, "-1"), end);
```

Notice that the program is a named function, and that what it needs (the level) arrives as its
input rather than as a captured variable: a simulator that runs it in another process can still
name it. Notice too that the seam promises nothing about scheduling by itself: this simulator
meets the seam's shape but none of a simulator's duties, which is why the conformance cases run
real programs through it and check how they end.

**A real part beside a simulated `Threads` does not compile.** `SimThreads` comes from
`world_tests`, this repository's own test crate (`tests/world/world-tests`), which a program of
yours cannot depend on: it is a `Threads` of its own type that forwards every call to
`NoThreads`, standing for a simulator's own `Threads`. Any simulator's `Threads` behaves the same.
The real environment part `StdEnv` is not scheduled by it.

```rust,compile_fail,E0277
use world_tests::SimThreads; // a simulator's own `Threads`
use worldports::{NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, World};
use worldports_host::{ManualClock, StdEnv, parts};

fn in_world<W: World>(w: W) -> W {
    w
}

let _ = in_world(parts! {
    clock: ManualClock::at("2026-12-11T14:30:00Z"),
    fs: NoFs,
    env: StdEnv, // a real part: `StdEnv` is not scheduled by `SimThreads`
    os: NoOs,
    net: NoNet,
    processes: NoProcesses,
    signals: NoSignals,
    shm: NoShm,
    loader: NoLoader,
    random: NoRandom,
    threads: SimThreads,
});
```

Notice where the error lands: at the use of the parts as a `World`, naming the part and the
`Threads`, before any run could block.

-----

## 5. Guarantees and limits

**What the contract guarantees:**

- The scheduling points are the list in section 2, and no others: a simulator that switches at exactly
  those points sees every place where the order of world calls could matter.
- On `Host` every point costs nothing: the world types are std's, and the hook is one
  thread-local load that answers `None`.
- Every world's parts are scheduled by its `Threads`, checked at compile time, so a world whose
  `Threads` is a simulator's has no part that blocks in the kernel unseen.
- `ManualClock` keeps its meaning under a simulator that opts it in: time moves only when the
  program advances it, and an advance from any thread wakes its sleepers.
- The cells stay sound when a point unwinds.

**What a simulator cannot see.** A simulator explores *orders of world calls*. Everything below
is outside that, and each has its own tool:

| Not seen | Why | Found instead by |
|---|---|---|
| **weak memory**: a reordering the processor or compiler makes under `Relaxed`, `Acquire` or `Release` | one thread runs at a time, so every run it shows is **sequentially consistent**: every thread sees every store in one order. A missing `Release` on `Host` is a bug it cannot show | Loom, a TLA+ model, a litmus test |
| **data races** on plain (non-atomic) memory | in Rust this is undefined behaviour, not an interleaving; safe code cannot write one | Miri, ThreadSanitizer |
| a wait **outside the world**: `std::sync::Mutex`, a C library's lock, a raw `futex` | the thread blocks in the kernel holding the token; nothing else runs | the simulator stops the run and reports it (`RunEnd::Stopped`), naming the thread, its call `outside` |
| a **raw system call**, a `static` std atomic, a vDSO time read (a clock read the C library serves from a page the kernel maps into every process, with no system call) | not a world call, so not a point and not controlled | the lint list at build time ([12](12-staying-in-the-world.md)); a simulator's run-time trap ends the run |
| a **library's own thread** that runs none of the program's code | invisible to the contract by design ([13](13-threads.md) section 3g) | the library's own tests |
| a **real participant**: a real child process, file or region | refused at compile time; its timing is real | tests on `Host`, or a scripted child in the simulated world (a model of a child process whose output and exit the test writes in advance) |
| **fork** | a world whose `Threads` is a simulator's scheduler refuses fork, and its children are scripted | the fork cases on a real world ([16](16-fork.md)) |
| a store from a thread **outside the run** | it lands at a point no schedule records | reported as `unreplayable` in `RunEnd::Stopped` |

**What a deadlock looks like.** Two threads that wait on each other with deadlines both answer
`None` at their deadlines, as on `Host`, and the program's back-off path runs: a simulator does
not end the run for it. Only a cycle of waits whose every deadline lies past the simulator's
stated bound on simulated time (`Timestamp::MAX` always does) is reported as stopped.

-----

## 6. Checklist

- Shared memory between world threads is the world's types (`AtomicOf<W, V>`, `MutexOf<W, T>`),
  so a simulator schedules every access.
- No `std::sync::Mutex`, `OnceLock` initialiser or C library lock is held across a world call; a
  wait outside the world stops a simulated run.
- Code shared by every world (written once, not generic over `W`) that waits or reads time goes
  through `scheduler()`: `point` at a scheduling point, `block` for a wait.
- Every `point` and `block` call sits where an unwind would leave nothing half-done.
- Tests that move time use `ManualClock`, and a simulator that runs them opts the clock in with
  one `impl Scheduled<…> for ManualClock {}` after installing its hook on every thread.
- A failing simulated run's seed and printed schedule go into the bug report; the fix is checked
  by replaying that schedule.
- Ordering bugs (`Relaxed`, `Acquire`, `Release`) are checked separately, with Loom or a model.

-----

## 7. Further reading

- docs.rs: [`Scheduler`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduler.html),
  [`set_scheduler`](https://docs.rs/worldports/0.3.0/worldports/fn.set_scheduler.html),
  [`scheduler`](https://docs.rs/worldports/0.3.0/worldports/fn.scheduler.html),
  [`Scheduled`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html),
  [`ManualClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.ManualClock.html),
  [`Simulator`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Simulator.html),
  [`RunEnd`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.RunEnd.html),
  [`Schedule`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Schedule.html),
  [`Program`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.Program.html),
  [`StoppedThread`](https://docs.rs/worldports/0.3.0/worldports/conformance/struct.StoppedThread.html),
  [`panic_text`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.panic_text.html),
  [`CellId`](https://docs.rs/worldports/0.3.0/worldports/struct.CellId.html), and the
  simulator-only cases in the [`conformance`](https://docs.rs/worldports/0.3.0/worldports/conformance/index.html)
  module, from [`threads_sim_cached_wait`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.threads_sim_cached_wait.html)
  to [`sim_trap_fault`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.sim_trap_fault.html),
  and the `threads_sim_` cases on waits and spins.
- In this guide: [03 Time](03-time.md) for `ManualClock`; [13 Threads](13-threads.md);
  [14 Cells](14-cells.md) for the cells' points; [12 Staying in the world](12-staying-in-the-world.md)
  for the lints and the run-time trap; [17 Conformance](17-conformance.md) for running the cases.
- Deterministic simulation: FoundationDB's
  [testing approach](https://apple.github.io/foundationdb/testing.html), and the
  [Loom](https://docs.rs/loom) crate for exhaustive interleavings under the C11 memory model.
- Memory models: [*Rust Atomics and Locks*](https://marabos.nl/atomics/), chapter 3.
