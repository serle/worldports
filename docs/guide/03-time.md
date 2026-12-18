# Time: deadlines, the calendar and the cycle counter

This chapter teaches the three kinds of time a program reads and why worldports keeps them apart:
`Timestamp`, the world's step-free clock that every deadline is read on; `WallTime`, the calendar
time of a log line or an exchange's stamp, which no wait accepts; and `Ticks`, the processor's
cycle counter, for measuring short intervals. It then covers `ManualClock`, the clock a test moves
by hand. It builds on chapter [02](02-waiting.md), whose waits all take a `Timestamp` deadline.

-----

## 1. The problem: one clock cannot serve three jobs

A program asks the time for three different reasons.

- **To wait:** "give up on this connection 3 seconds from now".
- **To name a moment:** "this SPX quote was stamped at 14:31:30.25 UTC", "the market closes at
  16:00 New York time".
- **To measure:** "this order-book update took 1.8 microseconds".

Using one clock for all three goes wrong in a specific way for each.

The machine's **wall clock** (`CLOCK_REALTIME` in Linux) is its idea of the calendar time. It is
corrected from outside: by **NTP**, the network time protocol daemon, which either **slews** the
clock (runs it slightly fast or slow until it agrees) or **steps** it (sets it to a new value at
once), and by an operator's `date -s`. A step is what breaks a deadline.

```text
   wall clock                                    monotonic clock
   10:00:00  deadline = now + 3 s = 10:00:03     t+100 s  deadline = t+103 s
   10:00:01                                      t+101 s
      NTP steps the wall clock back one hour
   09:00:01  wait until 10:00:03 ...             t+102 s  (a step does not move it)
   ...       an hour and 2 seconds later         t+103 s  the wait ends, on time
   10:00:03  the wait ends
```

A 3-second liveness check becomes an hour; a step forward fires every pending deadline at once.
The **monotonic clock** (`CLOCK_MONOTONIC`) counts time since boot and is never stepped, only
slewed, so it is the clock for deadlines. But it has no calendar meaning: its zero is the boot,
and it means nothing to another machine.

Measuring short intervals has a third problem: reading either clock costs a few tens of
nanoseconds (about 20 ns on the machine in section 3e), the same order as the work being measured.

And a test has a fourth: real time passes on its own, so a test of a 60-second timeout either
waits 60 seconds or does not test the timeout.

-----

## 2. The idea: three types, never converted

worldports gives each job its own type, and refuses every conversion between them that would
hide a mistake.

```text
   +----------------------+   +----------------------+   +-----------------------+
   | Timestamp            |   | WallTime             |   | Ticks                 |
   | nanoseconds since    |   | nanoseconds since    |   | the cycle counter's   |
   | the clock's anchor   |   | 1970-01-01T00:00:00Z | count                 |
   |                      |   |                      |                       |
   | step-free            |   | stepped by NTP and   | becomes time only     |
   | process-local        |   | operators            | through a TickRate    |
   | for deadlines and    |   | for naming moments:  | for measuring short   |
   | durations            |   | logs, stamps, dates  | intervals             |
   |                      |   |                      |                       |
   | w.clock().now()      |   | w.os().clock_gettime | w.clock().ticks()     |
   |                      |   |   (WallClockId::..)  | w.clock().tick_rate() |
   +----------+-----------+   +-----------+----------+   +-----------+-----------+
              |                           |                          |
              +------ no conversion ------+                          |
              |      in either direction                            |
              +------------ Duration (a length of time) -------------+
                            is the only currency between them
```

- A **`Timestamp`** is an instant on the world's clock, counted from the clock's **anchor** (the
  instant its reading started: `Timestamp::ZERO`). In this chapter "anchor" always means that
  zero; the calendar time a `ManualClock` starts at is its **wall anchor** (section 3f). The
  world's clock is **monotonic**: it never goes backwards, and it moves only by its own source
  (real time, or a test's `advance`), never by an outside party's step. So a deadline computed
  once means the same instant to every wait. A `Timestamp` has no calendar form at all.
- A **`WallTime`** is a calendar time. No wait takes one. The one route from a calendar time to a
  deadline is a duration measured at the moment of waiting.
- **`Ticks`** are a bare count from the processor. A count becomes a `Duration` only through the
  clock's `TickRate`.

An analogy for the first two: a stopwatch and a wall calendar. You time a boiling egg with the
stopwatch, because someone could change the clock on the wall mid-boil; you write the date of the
dinner party from the calendar, because the stopwatch's zero means nothing to your guests.

-----

## 3. How worldports does it

### 3a. `Clock`: the world's clock

[`Clock`](https://docs.rs/worldports/0.3.0/worldports/trait.Clock.html) is the part a program
reads time through:

| Method | Answers |
|---|---|
| `now()` | the current `Timestamp` |
| `sleep_by(deadline)` | blocks the thread until the clock reaches `deadline`; only a wait, so no plain form |
| `sleep_by_async(deadline)` | a future that ends at `deadline` |
| `at_monotonic(nanos)` | the `Timestamp` at which the kernel's `CLOCK_MONOTONIC` read `nanos`, for a stamp a device or another process hands over; `None` from a clock that does not follow the kernel's |
| `ticks()` | the cycle counter, unordered |
| `ticks_ordered()` | the cycle counter, after every earlier instruction has finished |
| `tick_rate()` | the counter's rate, or why it has none |

`w.clock()` returns the clock by value, and **clones share one timeline**: a clone moved into a
worker thread and the test's own read the same time. The trait needs no `std`, so `Clock` and
`Timestamp` build on any target, a `#![no_std]` one included.

`Host`'s clock is [`SystemClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.SystemClock.html):
`CLOCK_MONOTONIC`, measured from the process's first read of it. It is zero-sized. NTP slews it,
and neither a step nor `date -s` moves it. `CLOCK_MONOTONIC` also stops while the machine is
suspended, so a timeout set before a suspend still has its time left after the resume.

### 3b. `Timestamp`: deadlines and durations

[`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html) is a `u64` of
nanoseconds since the anchor, which spans 584 years.

- `t + duration` is the deadline `duration` from `t`; it panics past 584 years, and
  `checked_add` answers `None` instead.
- `later - earlier` and `later.saturating_since(earlier)` are the `Duration` between them, or zero
  when `earlier` is in fact later: time between two readings never comes out negative.
- `Timestamp::ZERO` is the anchor, and `Timestamp::MAX` a deadline no wait reaches.
- It displays as the time since the anchor, `t+12.345678s`, never as a date.

**It never leaves its process.** A `Timestamp` is only meaningful in the process that read it.
`SystemClock`'s anchor is a value kept once per process (a `static`, set at the process's first
read of the clock). A worker started by the fork server (chapter [07](07-processes-signals.md))
comes from a process forked before the program's own `main` ran, so it sets its own anchor at its
own first read. A child made by a plain `fork` copies the parent's memory, anchor included, so its
`Timestamp`s happen to agree with the parent's; but that holds only if the parent had read the
clock before forking, and the contract does not promise it. *What goes wrong without the rule:* a
parent sends "finish by `t+40s`" to a worker whose anchor was set 30 seconds after the parent's,
and the worker reads it as 40 seconds from its own anchor. A deadline for another process travels
as a `Duration`, measured at the moment of sending.

### 3c. `WallTime`: the calendar, and only the calendar

[`WallTime`](https://docs.rs/worldports/0.3.0/worldports/struct.WallTime.html) is an `i64` of
nanoseconds since 1970-01-01T00:00:00Z (the **Unix epoch**), negative before it, so it spans the
years 1677 to 2262. It is what the kernel stamps a received packet with, what a file's times are,
and what a log line shows.

- It is read with [`w.os().clock_gettime(WallClockId::Realtime)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#tymethod.clock_gettime),
  or `WallClockId::Tai` for International Atomic Time (UTC without leap seconds, offset by the
  count the kernel was given). The clock read is a system call, not the clock part's: the world's
  `Clock` has no calendar.
- It parses and prints [RFC 3339](https://www.rfc-editor.org/rfc/rfc3339) text,
  `2026-12-11T14:30:00Z` or with an offset, `2026-12-11T09:30:00-05:00`; an offset is folded into
  UTC. It always prints UTC with nine fraction digits, so every stamp in a log has one width.
- A date that does not exist (`2026-02-29`) is refused. A leap second (`23:59:60`) is read as the
  first second of the next minute, since a `WallTime` counts none.

**No wait takes a `WallTime`, and it does not convert into a `Timestamp`.** To wait until a
calendar moment, measure how far away it is *now*, on the wall clock, and add that to the world's
clock:

```text
   close: WallTime = 2026-12-11T21:00:00Z          (16:00 in New York)
   left  = close.saturating_since(w.os().clock_gettime(Realtime))      a Duration
   deadline = w.clock().now() + left                                    a Timestamp
```

A wall-clock step after this line no longer moves the deadline. *What goes wrong without the
rule:* a deadline kept as a calendar time is re-read against a clock that can jump, which is the
hour-long 3-second wait of section 1.

### 3d. The cycle counter: `ticks` against `ticks_ordered`

Every modern processor has a **cycle counter**, a register that counts up at a fixed rate and can
be read by a single instruction, with no system call. On x86-64 it is the **TSC** (time stamp
counter), read by `rdtsc`; on AArch64 it is the virtual counter `CNTVCT_EL0`, read by
`mrs`. A read costs a few nanoseconds, against tens for a clock read.

The subtlety is **out-of-order execution**: a processor runs instructions as soon as their inputs
are ready, not strictly in program order. A plain counter read can therefore execute *before*
earlier instructions have finished, and the measurement edge slips into the work.

```text
   program order:     ticks()   [ work being measured ]   ticks()
                         |                                   |
   what the core does:   |      the second read is ready at once, so it may run
                         |      while the last of the work is still in flight:
                         v                                   v
                      start  [ work ...........[read]...... ]   the end edge is early

   ticks_ordered():   a fence first, then the read: the read waits for every earlier
                      instruction to finish, so the edge is where the program put it
                          x86-64:   lfence ; rdtsc
                          AArch64:  isb ; mrs cntvct_el0
```

- [`ticks()`](https://docs.rs/worldports/0.3.0/worldports/trait.Clock.html#method.ticks) is the
  bare read, the cheapest: `rdtsc`, or `mrs` alone. Use it for a coarse stamp, where a few
  instructions either way do not matter.
- [`ticks_ordered()`](https://docs.rs/worldports/0.3.0/worldports/trait.Clock.html#method.ticks_ordered)
  waits for every earlier instruction first: `lfence` then `rdtsc` on x86-64 (cheaper than
  `rdtscp`, and needs no processor number because the counter is the same on every core), and
  `isb` then `mrs` on AArch64. Use it at the edges of a measurement.

A count is not a time. [`tick_rate()`](https://docs.rs/worldports/0.3.0/worldports/trait.Clock.html#method.tick_rate)
answers a [`TickRate`](https://docs.rs/worldports/0.3.0/worldports/struct.TickRate.html), a
fixed-point conversion with no division on the hot path:

```text
   nanoseconds = (ticks × mult) >> shift

   a 4 GHz counter: a quarter nanosecond per tick
   mult = 2^32 / 4 = 1_073_741_824, shift = 32
   4_000 ticks × 1_073_741_824 >> 32 = 1_000 ns
```

`TickRate::to_ticks(d)` goes the other way, so a hot loop precomputes a timeout as a count once
and then compares counts. `parts()` and `from_parts` carry the rate into a shared header, so
another process converts the stamps one wrote.

**Discovering the rate** happens once per process, at the first `tick_rate` call:

```text
   x86-64                                          AArch64
   is the TSC invariant? (CPUID 0x80000007,        read CNTFRQ_EL0, the counter's
     EDX bit 8: constant rate, keeps counting        frequency the firmware states
     in sleep states)                              0 ?  -> RateUnavailable
       no  -> NotInvariant                         else -> the rate
   is the kernel's clocksource "tsc"?
       no  -> ClocksourceNotTsc("hpet", ...)
   may this process open a perf event?
       yes -> the kernel's own conversion, from the perf page
       no  -> two bracketed reads of the TSC against CLOCK_MONOTONIC_RAW,
              10 ms apart: the rate is ticks over nanoseconds
```

On every call it also checks whether reading the counter is disabled for the calling thread
(`prctl(PR_SET_TSC)`), which is a per-thread setting: then a read faults, and `tick_rate` answers
`CounterDisabled`. **So call `tick_rate` on a thread, and get `Ok`, before calling `ticks` on that
thread.** *What goes wrong without it:* on a thread whose counter is disabled, the first `ticks`
is a segmentation fault; on a machine whose TSC is not invariant, counts taken at different
frequencies are converted at one rate and every measurement is wrong.

A world whose clock is not the real machine's (a `ManualClock`, a simulator's) answers the
provided defaults: its counter is its own nanosecond reading, at `TickRate::NANOS`, one tick per
nanosecond. So under a manual clock the counter moves only when the clock does.

### 3e. Numbers from one machine

These come from a small benchmark program over `Host` (not in the repository; its method is all
here, so it is easy to rebuild), built in release (fat LTO, one codegen
unit, rustc 1.100.1) and pinned to one idle core with `taskset -c 6`, on an AMD Ryzen
Threadripper PRO 9975WX under Linux 7.0, in three processes. Each cost is the average over 10
million reads in a tight loop after a million of warm-up, measured with `ticks_ordered` at the
edges, so it includes the loop's own few instructions.

| Measured | Run 1 | Run 2 | Run 3 |
|---|---|---|---|
| `tick_rate()` | `mult: 1075355152, shift: 32` | `mult: 1075354594, shift: 32` | `mult: 1075355240, shift: 32` |
| that rate | 3.994 GHz | 3.994 GHz | 3.994 GHz |
| `ticks()` per read | 7.51 ns | 7.52 ns | 7.54 ns |
| `ticks_ordered()` per read | 12.43 ns | 12.47 ns | 12.47 ns |
| `now()` per read | 19.66 ns | 19.70 ns | 19.71 ns |
| a 1 s `sleep_by`, by `now` | 1.000072 s | 1.000079 s | 1.000078 s |
| the same sleep, by ticks | 1.000064 s | 1.000070 s | 1.000069 s |

Three things to read from it. The ordered read costs about 5 ns more than the plain one: that is
the fence. A clock read costs more than either. And the rate differs between runs by about one
part per million: the Threadripper refuses perf events to unprivileged processes
(`kernel.perf_event_paranoid` is 4), so the rate came from the 10 ms paired reads, which carry that
much noise; the perf page, where allowed, states the kernel's own conversion. The AArch64 path has
been compiled and checked by clippy for that target, but has not yet run on AArch64 hardware.

### 3f. `ManualClock`: time moves only when the test says

[`ManualClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.ManualClock.html) is
a clock a test moves by hand, composed into a world with `parts! { clock: .. }`.

- `ManualClock::at("2026-12-11T14:30:00Z")` starts at `Timestamp::ZERO`, and remembers that
  calendar time as its **wall anchor** (`wall_anchor()`), for a test's own model of the wall
  clock. `ManualClock::starting(t)` starts at `t`, with the Unix epoch as its wall anchor.
- `advance(d)` moves it forward by `d`; `advance_to(t)` moves it to `t`, and does nothing when `t`
  is not ahead: **it never runs backwards**. Each wakes every `sleep_by` and `sleep_by_async`
  whose deadline has passed.
- Clones share one timeline. Never advanced, it is the clock on which nothing ever happens.

**It does not track threads.** An advance does not wait for a worker to reach its next wait.

```text
   test thread                            worker thread
   spawn worker
   clock.advance(1 s)   now = t+1s
                                          (only now reaches its wait)
                                          sleep_by(start + 500 ms)
                                            now is t+1s, past the deadline: returns at once
   ...the worker never "slept"; it saw the new time when it got there
```

That is correct, but a test that needs "advance, then wait until every thread has parked" needs a
scheduler that sees every thread, which is what a simulator provides (chapter [15](15-simulation.md)). Under a thread
with a simulator's scheduler installed, `now` becomes a **scheduling point** (a call at which the
simulator may switch to another thread; chapter [15](15-simulation.md) defines it) and
`sleep_by` blocks in the scheduler.

**With real parts beside it,** `Host`'s system-call waits read their deadlines on the manual
clock, and answer "nothing yet" only once that clock has passed the deadline (chapter
[02](02-waiting.md), section 3e). Each sleeps in the kernel for the time left on the clock, in
real time, then reads the clock again and waits again if the deadline is still ahead. So a wait
100 ms ahead on a manual clock that nothing moves does not end after 100 ms: it is held until
its event comes or the test advances the clock. A test that wants such waits to time out moves
the clock from another thread while they wait (a *pump*: a loop that sleeps a little and calls
`advance`), at whatever pace it likes.

[`TokioClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.TokioClock.html)
(feature `tokio`) is tokio's clock, for an async program on tokio. Under tokio's paused time it
**advances on its own when the runtime is idle**, so it is not strictly test-driven;
`ManualClock` is.

-----

## 4. Usage

**A retry backoff, tested in no time.** The deadlines are `Timestamp`s, and the test moves the
clock across each one.

```rust
use std::time::Duration;

use worldports::{Timestamp, prelude::*};
use worldports_host::{ManualClock, parts};

/// Reconnects to the SPX feed with a doubling backoff, capped at 8 seconds.
struct Backoff {
    next_try: Timestamp,
    delay: Duration,
}

impl Backoff {
    fn after_failure<W: World>(&mut self, w: &W) {
        self.next_try = w.clock().now() + self.delay;
        self.delay = (self.delay * 2).min(Duration::from_secs(8));
    }

    fn may_try<W: World>(&self, w: &W) -> bool {
        w.clock().now() >= self.next_try
    }
}

let clock = ManualClock::at("2026-12-11T14:30:00Z");
let w = parts! { clock: clock.clone() };
let mut b = Backoff { next_try: Timestamp::ZERO, delay: Duration::from_secs(1) };

for wait in [1, 2, 4, 8, 8] {
    b.after_failure(&w);
    clock.advance(Duration::from_secs(wait) - Duration::from_millis(1));
    assert!(!b.may_try(&w), "one millisecond early");
    clock.advance(Duration::from_millis(1));
    assert!(b.may_try(&w), "exactly on time");
}
assert_eq!(w.clock().now().to_string(), "t+23s");
```

Notice that 23 seconds of backoff were checked to the millisecond at every edge, and the test took
no time; `now` prints as time since the anchor, never as a date.

**A calendar moment as a deadline.** The SPX close is a calendar time; the wait is for a duration
measured now.

```rust
use std::time::Duration;

use worldports::{WallClockId, WallTime, prelude::*};
use worldports_host::Host;

let close: WallTime = "2026-12-11T16:00:00-05:00".parse().expect("RFC 3339");
assert_eq!(close.to_string(), "2026-12-11T21:00:00.000000000Z"); // folded into UTC
assert_eq!(close.saturating_since("2026-12-11T14:30:00Z".parse().expect("RFC 3339")), Duration::from_secs(6 * 3600 + 30 * 60));

let w = Host;
let before = w.clock().now();
let left = close.saturating_since(w.os().clock_gettime(WallClockId::Realtime)); // zero once it has passed
let deadline = w.clock().now() + left;
assert!(deadline >= before);

assert!("2026-02-29T12:00:00Z".parse::<WallTime>().is_err()); // no such date
```

Notice the order of operations: the wall clock is read once, the difference becomes a `Duration`,
and only the `Duration` crosses into the deadline clock.

**Measuring with the cycle counter.** Ask for the rate first, on this thread; fence the edges;
convert once at the end.

```rust
use std::time::Duration;

use worldports::prelude::*;
use worldports_host::{Host, ManualClock};

let clock = Host.clock();
match clock.tick_rate() {
    Ok(rate) => {
        let start = clock.ticks_ordered();
        let mid = (1..=1_000_u64).map(std::hint::black_box).sum::<u64>(); // the work
        let end = clock.ticks_ordered();
        assert_eq!(mid, 500_500);
        let took = rate.to_duration(end.wrapping_since(start)); // the count between them, even if the counter wrapped
        assert!(took < Duration::from_secs(1));

        let budget = rate.to_ticks(Duration::from_micros(10)); // a timeout as a count, once
        assert!(rate.to_duration(budget) >= Duration::from_micros(10));
    }
    // A virtual machine with no invariant counter, say: measure with `now()` instead.
    Err(why) => eprintln!("no cycle counter here: {why}"),
}

// A manual clock's counter is its own nanosecond reading.
let manual = ManualClock::at("2026-12-11T14:30:00Z");
manual.advance(Duration::from_micros(3));
assert_eq!(manual.ticks().as_raw(), 3_000);
assert_eq!(manual.tick_rate().map(|r| r.parts()), Ok((1, 0)));
```

Notice the `Err` arm: `tick_rate` can refuse, and a program must have another way to measure.

**A sleeper woken by an advance.** A worker sleeps on the manual clock; the test moves time past
its deadline, and the worker wakes whether it reached its sleep before the advance or after.

```rust
use std::{thread, time::Duration};

use worldports::prelude::*;
use worldports_host::{ManualClock, parts};

let clock = ManualClock::at("2026-12-11T14:30:00Z");
let w = parts! { clock: clock.clone() };
let deadline = w.clock().now() + Duration::from_millis(500);

let worker_clock = w.clock(); // a clone: the same timeline
let worker = thread::spawn(move || {
    worker_clock.sleep_by(deadline);
    worker_clock.now()
});

clock.advance(Duration::from_secs(1));
let woke_at = worker.join().expect("the worker ends");
assert_eq!(woke_at.to_string(), "t+1s");
```

Notice that the worker reports `t+1s`, not `t+0.5s`: a manual clock jumps, and a sleeper sees the
time it jumped to.

-----

## 5. Guarantees and limits

- **The world's clock is monotonic.** `SystemClock` is `CLOCK_MONOTONIC` from the process's
  anchor; `ManualClock` never goes backwards and moves only when the test advances it.
- **A `Timestamp` and a `WallTime` never convert into each other**, and no wait takes a
  `WallTime`. The compiler enforces it: there is no `From` either way.
- **A `Timestamp` is process-local.** Nothing stops you sending its nanoseconds to another
  process; it may mean the wrong instant there (a fork-server worker has its own anchor, and even
  a forked child's agreement is not promised). Send a `Duration`.
- **`CLOCK_MONOTONIC` stops during suspend.** A deadline means "this much running time", not "this
  much elapsed calendar time" across a suspend.
- **The cycle counter is for measurement.** It is not entropy, and its counts are time only
  through `tick_rate`, which can refuse (`NotInvariant`, `ClocksourceNotTsc`, `CounterDisabled`,
  `RateUnavailable`). The paired-read rate carries about a part per million of noise.
- **The AArch64 counter path has not yet run on AArch64 hardware**; it is compiled and linted for
  that target.
- **`ManualClock` does not track threads,** and `Host`'s real waits beside it sleep in real time
  between two reads of it, so an advance is seen when the current sleep ends, not at once.
  Fully virtual time needs a simulator.
- **`SystemClock`'s `sleep_by_async`** is served by one timer thread per process, which does not
  survive `fork` and is not tokio's timer (its paused time neither moves nor waits for it).

-----

## 6. Checklist

- Is every deadline a `Timestamp` from `w.clock().now()`, never a `WallTime` or an `Instant`?
- Does every calendar moment (a market close, an expiry) become a deadline only through a
  `Duration` measured at the moment of waiting?
- Do log lines and exchange stamps use `WallTime` from `os().clock_gettime`, never a `Timestamp`?
- Does a deadline sent to another process travel as a `Duration`?
- Before any `ticks` on a thread, did that thread get `Ok` from `tick_rate`, with a fallback for
  `Err`?
- Are measurement edges `ticks_ordered`, with plain `ticks` only for coarse stamps?
- Does each time-dependent test use a `ManualClock`, crossing each edge exactly, with no `sleep`?

-----

## 7. Further reading

- [`Clock`](https://docs.rs/worldports/0.3.0/worldports/trait.Clock.html),
  [`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html),
  [`WallTime`](https://docs.rs/worldports/0.3.0/worldports/struct.WallTime.html),
  [`WallClockId`](https://docs.rs/worldports/0.3.0/worldports/enum.WallClockId.html),
  [`Ticks`](https://docs.rs/worldports/0.3.0/worldports/struct.Ticks.html),
  [`TickRate`](https://docs.rs/worldports/0.3.0/worldports/struct.TickRate.html) and
  [`TickRateError`](https://docs.rs/worldports/0.3.0/worldports/enum.TickRateError.html).
- [`SystemClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.SystemClock.html),
  [`ManualClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.ManualClock.html)
  and [`TokioClock`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.TokioClock.html).
- In this guide: [02 The waiting rule](02-waiting.md), whose deadlines this clock measures;
  [15 Simulation](15-simulation.md) for `ManualClock` under a scheduler;
  [05 Net](05-net.md) for the kernel's packet stamps, which are `WallTime`s.
- [`clock_gettime(2)`](https://man7.org/linux/man-pages/man2/clock_gettime.2.html) for
  `CLOCK_REALTIME`, `CLOCK_MONOTONIC`, `CLOCK_MONOTONIC_RAW` and `CLOCK_TAI`;
  [`prctl(2)`](https://man7.org/linux/man-pages/man2/prctl.2.html) for `PR_SET_TSC`;
  [`perf_event_open(2)`](https://man7.org/linux/man-pages/man2/perf_event_open.2.html) for the
  perf page's `time_mult` and `time_shift`.
- [RFC 3339](https://www.rfc-editor.org/rfc/rfc3339), the text form of a `WallTime`.
