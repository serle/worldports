# Threads, locks and atomics: sharing work through the world

This chapter covers the `Threads` part: how a program starts its threads and waits for them,
how one thread puts itself to sleep until another wakes it, and the locks and atomics that
threads share. Every wait has a deadline, every operation is a call on the world, and on `Host`
each one is the same machine code as the std form. It ends with what happens to a thread whose
handle is dropped, and which threads a library may start. How a simulated world uses all of this
to choose the order threads run in is chapter [15](15-simulation.md).

-----

## 1. The problem

Some terms first.

- A **thread** is a second line of execution inside one process. Threads share the process's
  memory, so two of them can read and write the same variable.
- **Joining** a thread waits for it to end and collects the value its function returned.
- A **mutex** (mutual exclusion lock) is a value only one thread can hold at a time; a second
  thread that wants it waits until the first lets go.
- An **atomic** is a variable whose reads and writes cannot be torn or interleaved half-way: a
  `fetch_add(1)` from each of two threads always adds two.
- A **futex** (fast user-space mutex) is the Linux call behind every waiting lock: "sleep while
  this 32-bit word still holds the value I saw", and "wake the threads sleeping on this word".

Two things go wrong when threads share memory through std alone.

**A wait with no deadline is a hang no test can bound.** `std::sync::Mutex::lock`,
`Condvar::wait`, `Barrier::wait` and `JoinHandle::join` all wait forever. If the thread that
should release the lock is stuck (blocked on a socket, spinning on a flag nobody sets, or simply
buggy), the waiter never returns. In a test suite that is a job killed by the CI runner's timer
an hour later, with no report of which thread waited on what.

**A wait the world cannot see cannot be scheduled.** Take an order book's event queue: a worker
thread pushes events onto it and then wakes the waiter, and a waiter thread checks the queue and,
finding it empty, goes to sleep until it is woken. If the worker pushes and sends its wake in the
instant between the waiter's check and its sleep, the wake is lost and the waiter sleeps with an
event waiting: a **lost wake**. The bug needs the worker to run in a window two instructions wide;
on a real machine that is once in a million runs. A simulated world that runs one thread at a time can
choose that order on purpose and replay it, but only if every point where threads meet (a lock,
an atomic, a park) is a call it sees. A raw `std` atomic or a `std::sync::Mutex` is invisible to
it, and a thread blocked in the kernel while it is the one allowed to run stops the whole
simulation.

-----

## 2. The idea

**Every interaction between threads is a call on the world, and every wait takes a deadline.**
The program reaches its threads through `w.threads()`, and names its shared memory through the
world's types. The world decides what each one is:

```text
                    program code, generic over W: World
                                   |
            w.threads().spawn / join_by / park_by / lock_by ...
            AtomicOf<W, u64>, MutexOf<W, T>, CondvarOf<W>, BarrierOf<W>
                                   |
            +----------------------+------------------------+
            |                      |                        |
          Host                 NoThreads              a simulated world
   std threads, std atomics,   one thread only:     real OS threads, but one
   futex locks with deadlines  spawn refused;        runs at a time; each call
   (same machine code as std)  locks work (one       is a scheduling point: a
                               thread): a free lock  place it may switch
                               is taken, a held one  threads (15)
                               answers None
```

Each wait follows the waiting rule of chapter [02](02-waiting.md): the plain verb (`join`,
`lock`) never waits and answers "nothing yet" at once, and the `_by` form (`join_by`, `lock_by`,
`park_by`, `condvar_wait_by`, `barrier_wait_by`) waits until a [`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html) on the world's clock
and then answers `None`. Reaching a deadline is an answer, not an error. Each `_by` form takes a
last look at its deadline: a thread that ended, a lock freed, a permit given or a generation
completed as the futex wait timed out is answered, not `None`. A notify is a hint, not a value,
so `condvar_wait_by` answers `None` at its deadline even if a notify landed then; the notify is
passed on to another waiter, never lost, and the caller rechecks its condition as with any
condvar.

```text
  lock_by(&m, deadline), m held by another thread

  time ──────────────────────────────────────────────────────────────►
  caller:  try word ── held ── futex_wait(word, until deadline) ──┐
                                                                  │ woken, or deadline
           try word again ◄───────────────────────────────────────┘
              ├─ free  → Some(guard)
              └─ held and deadline passed → None   (the caller backs off, logs, retries)
```

A deadlock of timed waits therefore ends in timeouts. Two threads that lock two mutexes in
opposite orders, each with a deadline, both get `None`, and the program's back-off path runs.

-----

## 3. How worldports does it

### 3a. Starting and joining

[`Threads::spawn`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.spawn) starts a thread named `name` running a closure and returns a handle. The name
is at most 15 bytes (the kernel keeps no more) and holds no NUL; a longer one is `InvalidInput`.
[`Threads::join`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.join) looks at the handle: `Ok(None)` while the thread runs, and the thread's result
once it has ended. [`Threads::join_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.join_by) waits until the thread ends or the deadline passes. The
result is std's `thread::Result<R>`, so a panic in the thread arrives as `Err(payload)` and never
crosses into the joiner. A joined handle is spent: joining it again is `InvalidInput`.

*What goes wrong without the deadline:* a thread whose last act is a C library destructor that
blocks (a vendor library flushing a log to a stalled disk) holds std's `join` forever. On `Host`
the handle watches the thread's own pidfd (a descriptor the kernel makes readable once the thread
has fully exited), so `join_by` returns at its deadline even then.

### 3b. Parking

**Parking** is the simplest sleep-and-wake between two threads. Each thread has one **permit**,
a flag that is either given or not.

```text
            unpark(t)                     park_by(deadline) by t
   ┌──────────────────────────┐      ┌──────────────────────────────────┐
   ▼                          │      │                                  ▼
 permit = 0  ───────────────► permit = 1 ─── taken by park_by ──► permit = 0, Some(())
   │
   └── park_by(deadline) with no permit: sleep; an unpark wakes it (Some(())),
       the deadline ends it (None)
```

[`Threads::unpark`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.unpark) gives a thread its permit (giving it twice is the same as once), and
[`Threads::park_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.park_by) takes the calling thread's permit, sleeping until one arrives or the
deadline passes. Because the permit is remembered, an unpark that arrives *before* the park is
not lost: the park takes it and returns at once. A thread to unpark is named by a
[`Threads::Thread`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#associatedtype.Thread), from [`Threads::current`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.current), or from [`Threads::thread_of`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.thread_of) a handle.

Parking says only "something may have changed". The waiter re-checks its own condition (usually
an atomic) in a loop, as the first usage example does.

### 3c. The locks

The part's [`Threads::mutex`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.mutex) makes a mutex; [`Threads::lock`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.lock) takes it only if it is free, and
[`Threads::lock_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.lock_by) waits for it to the deadline. The guard reads and writes the value and
unlocks when dropped. Three rules differ from std, each for a reason:

| Rule | Why |
|---|---|
| `lock` is the look and never waits | no plain verb in worldports waits; `lock_by` is the wait |
| the mutex does not **poison** (std marks a mutex whose holder panicked, and every later `lock` returns an error) | a panic is read once, from `join_by`'s `thread::Result`, not from every lock |
| `condvar_wait_by` answers `Some(guard)` only if it took the mutex back by the deadline; `None` means the caller does not hold it | answering a guard in every case would mean re-taking the mutex after the deadline with no bound, the hang the part exists to remove |

A **condition variable** (condvar) lets a thread holding a mutex sleep until another thread says
the protected value changed. [`Threads::condvar_wait_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.condvar_wait_by) unlocks the guard's mutex, sleeps until
a [`Threads::condvar_notify_one`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.condvar_notify_one) or [`Threads::condvar_notify_all`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.condvar_notify_all) or the deadline, then
re-takes the mutex. Every platform's condvar may wake with no notify (a *spurious* wake), so the
caller re-checks its condition in a loop:

```text
  g = lock_by(m, deadline)?                 the guard, or give up at the deadline
  while !condition(&g) {
      g = condvar_wait_by(cv, g, deadline)?  unlock, sleep, re-lock: or None, not holding m
  }
  use g
```

A **barrier** lines up a fixed number of threads: each arrives with
[`Threads::barrier_wait_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html#tymethod.barrier_wait_by), and all are released when the last arrives. The one that completed
the group gets `Some(true)`, the others `Some(false)`, and a thread whose deadline passes first
gets `None` and is no longer counted, so the group then waits for one more arrival. A barrier
counts at most 65,535 threads.

*What goes wrong with std's:* `std::sync::Mutex::lock` blocks in the kernel with no deadline. On
`Host` that is a possible hang; in a simulated world it is a certain one, since the thread that
holds the lock never gets its turn to release it.

### 3d. The atomics

The world names its atomics by type, through aliases beside [`World`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html):

| Alias | What it names | On `Host` |
|---|---|---|
| [`AtomicOf<W, V>`](https://docs.rs/worldports/0.3.0/worldports/type.AtomicOf.html) | an atomic integer, `V` one of `u8`..`u64`, `i8`..`i64`, `usize`, `isize` ([`Word`](https://docs.rs/worldports/0.3.0/worldports/trait.Word.html)) | std's atomic itself: `AtomicOf<Host, u64>` *is* `AtomicU64` |
| [`AtomicBoolOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.AtomicBoolOf.html) | an atomic `bool` | `AtomicBool` |
| [`AtomicPtrOf<W, T>`](https://docs.rs/worldports/0.3.0/worldports/type.AtomicPtrOf.html) | an atomic pointer | `AtomicPtr<T>` |
| [`MutexOf<W, T>`](https://docs.rs/worldports/0.3.0/worldports/type.MutexOf.html), [`MutexGuardOf<'a, W, T>`](https://docs.rs/worldports/0.3.0/worldports/type.MutexGuardOf.html) | the part's mutex and its guard | `LibcMutex<T>`, a futex word |
| [`CondvarOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.CondvarOf.html), [`BarrierOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.BarrierOf.html) | the condvar and barrier | futex words |
| [`JoinHandleOf<W, R>`](https://docs.rs/worldports/0.3.0/worldports/type.JoinHandleOf.html), [`ThreadOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.ThreadOf.html) | a started thread, a thread to unpark | std's handle with a done word and a pidfd |

Each atomic has std's method set name for name, through [`AtomicWord`](https://docs.rs/worldports/0.3.0/worldports/trait.AtomicWord.html), [`AtomicFlag`](https://docs.rs/worldports/0.3.0/worldports/trait.AtomicFlag.html) and
[`AtomicPointer`](https://docs.rs/worldports/0.3.0/worldports/trait.AtomicPointer.html): `load`, `store`, `swap`, `compare_exchange`, `fetch_add`, `update` and the
rest, with std's `Ordering`. An **ordering** says what other memory a thread is guaranteed to
see along with the atomic's value: `Release` on a store publishes every write the thread made
before it, and an `Acquire` load that reads that store sees them all; `SeqCst` adds one global
order of all `SeqCst` operations. Two methods are extra: `as_std` lends the word as std's atomic,
to hand to a kernel call (`futex_wait_by`, the spins); a load or store through it is no world
call, so it makes no scheduling point and no simulator sees it, and a program stores to a world
word through the world atomic. The `unsafe` `from_ptr` views a word another party laid out (a
ring's head in shared memory, a registered region a device writes, a C library's global) as the
world's atomic: this is how code generic over a world reads such a word. On `Host` the view is
the `core` atomic; a simulated `Threads` schedules its accesses as it does any world atomic's.

*A `static` atomic is outside the world.* An associated type cannot be the type of a `static` in
generic code, so a counter shared by world threads lives in a value they share (an `Arc`, a
field), not in a `static`. Chapter [12](12-staying-in-the-world.md) covers the lint that flags
the raw forms.

### 3e. What it costs on `Host`: nothing

On `Host` every alias resolves to the std type, so code written against `AtomicOf<W, u64>`
compiles to exactly what `AtomicU64` would. Each operation below was put in a generic function of
its own, `#[inline(never)]`, such as `fn bump<W: World>(w: &W, a: &AtomicOf<W, u64>) -> u64`,
built in release with fat LTO for x86-64, and disassembled with `objdump -d` (in the `store` row
the stored value was a constant, 1):

| Operation | Instructions |
|---|---|
| `fetch_add(1, Relaxed)` | `mov $0x1,%eax; lock xadd %rax,(%rdi); ret` |
| `compare_exchange(6, 7, AcqRel, Acquire).is_ok()` | `mov $0x7,%ecx; mov $0x6,%eax; lock cmpxchg %rcx,(%rdi); sete %al; ret` |
| `load(Acquire)` | `mov (%rdi),%rax; ret` |
| `store(1, SeqCst)` | `mov $0x1,%eax; xchg %rax,(%rdi); ret` |
| `w.threads().spin_hint()` | `pause; ret` |

The mutex is the same three-state futex word std uses on Linux: an uncontended `lock_by` is one
`lock cmpxchg`, the guard's drop one `xchg`, and the deadline is read only on the contended path.

**Measured against std.** A small benchmark program (not in the repository; the method below is
all of it), built in release (fat LTO, one codegen
unit, rustc 1.100.1) and pinned to one otherwise idle core with `taskset -c 6`, times each
operation 10 million times after a million of warm-up, on `Host`:

```text
   the part's mutex:   *threads.lock_by(&m, far_deadline).expect("free") += 1;   guard dropped
   the plain look:     *threads.lock(&m).expect("free") += 1;                    guard dropped
   std's mutex:        *s.lock().expect("not poisoned") += 1;                    guard dropped
   the world's atomic: a.fetch_add(1, Relaxed)    with a: AtomicOf<Host, u64>
   std's atomic:       b.fetch_add(1, Relaxed)    with b: AtomicU64
```

Three processes of two runs each, on an AMD Ryzen Threadripper PRO 9975WX under Linux 7.0, gave
these ranges:

| Operation, uncontended | ns per operation |
|---|---|
| the part's mutex, `lock_by` and unlock | 8.04–8.09 |
| the part's mutex, `lock` and unlock | 8.04–8.09 |
| `std::sync::Mutex`, `lock` and unlock | 8.04–8.10 |
| `fetch_add` through `AtomicOf<Host, u64>` | 3.93–3.95 |
| `fetch_add` on `AtomicU64` | 3.93–3.95 |

The ranges overlap: the deadline and the missing poison check cost nothing measurable, and both
`fetch_add` rows are the latency of one `lock xadd`. One mistake in the method is worth showing:
a first process pinned to core 2, which another program was using, reported 26–39 ns for every
mutex row and 13–19 ns for the atomics. A shared core measures the
neighbour, not the code, so pick an idle one. The second usage example checks the alias at
compile time.

### 3f. A handle dropped, and a handle kept

Dropping an unjoined [`JoinHandleOf<W, R>`](https://docs.rs/worldports/0.3.0/worldports/type.JoinHandleOf.html) **detaches** the thread, as std's does: it runs on,
and nobody can join it. That is sometimes a bug (a worker that should have been joined at
shutdown) and sometimes a choice (a thread that lives as long as the process), and a world must
tell the two apart. So there are two paths, and `Host` reports each to its kernel's
[`Kernel::leak`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html#method.leak) hook, which a counting kernel records:

| What the program did | Reported as | Meaning |
|---|---|---|
| dropped the handle while its thread still ran, in the process that started it | [`Leaked::Detached`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.Leaked.html#variant.Detached) `{ name }` | possibly a mistake: the one report made from a drop |
| called `handle.leak()` ([`Leak`](https://docs.rs/worldports/0.3.0/worldports/trait.Leak.html)) | [`Leaked::Thread`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.Leaked.html#variant.Thread) `{ name }` | kept on purpose, for the rest of the process |
| dropped the handle of a thread that had ended | nothing | nothing outlives the handle |

`leak` is not `mem::forget` under another name: it is a call a world can see, so a test that
counts what is still running at its end can tell "kept by design" from "leaked by mistake". The
fourth usage example records both reports.

### 3g. Threads a library starts

A program links libraries (a GPU driver, a NIC's user-space library, a resolver) that start
threads of their own. The contract sorts them into three classes by **what code runs on them**. Two terms used below: a
**provider** is the user-space library for one kind of device (an RDMA NIC's, say), and its
**asynchronous-event thread** is the thread it starts to read the device's out-of-band reports
(a port going down) and hand them to the library.

| Class | Example | In a world |
|---|---|---|
| (a) the library's own thread, running none of the program's code | a GPU driver's internal threads, started at initialisation; a provider's asynchronous-event thread | library internals, like the library's own system calls. It can never make a world call, so it is invisible to the contract. In a simulated world the simulated driver replaces the library, and the thread does not exist |
| (b) a library thread that runs the program's code | a GPU stream callback or host function; a packet library's per-core worker function; glibc's thread for an asynchronous name lookup's notification | allowed only through an entry point that the library's wrapper declares as starting one. On `Host` it is an ordinary thread of the process, and every world call it makes is the real call; a simulated driver starts it through `spawn`, so it is scheduled |
| (c) any other library thread | a monitoring or profiling thread a configuration key would start | refused: the library's wrapper must not offer the entry point, or must refuse the configuration |

*Why three, not "no library threads":* a library whose initialisation starts threads cannot be
refused without refusing the library, and a thread that never runs the program's code can never
make a world call, so it is harmless to the contract on both sides. A callback the library runs
on the *calling* thread, inside one of its polling calls, simply runs on that thread.

worldports 0.3 does not enforce these classes for you: it has no wrapper over any vendor library.
They are the rule a **library wrapper** (the crate that puts a vendor's C library behind a world)
must follow. A companion device layer that wraps GPU, NIC and storage libraries this way is
planned for a later release; until then, a program that wraps a vendor library itself applies the
table to each of the library's entry points.

### 3h. `NoThreads`

[`NoThreads`](https://docs.rs/worldports/0.3.0/worldports/struct.NoThreads.html) is the stand-in for a program of one thread: `spawn` answers `Unsupported`, and
`park_by` and `condvar_wait_by` answer `None` at once (no other thread could wake them). Its
locks work, since one thread can always take a free lock; a lock that is already held (by the
same thread) answers `None` at once, even from `lock_by`, since no other thread could release it.
So single-threaded code built on a stand-in world keeps its locking code unchanged.

### 3i. Where the simulator comes in

In a simulated world every call of this part, every operation on its atomics, and a guard's drop
are **scheduling points**: places where the simulator may switch which thread runs. On `Host`
they cost nothing, as section 3e showed. Chapter [15](15-simulation.md) explains the points, the seed
and the replay.

-----

## 4. Usage

**Handing a value to a worker and parking until it answers.** The program is generic over the
world and runs here on `Host`. Every wait is bounded by one deadline.

```rust
use std::{
    sync::{
        Arc,
        atomic::Ordering::{Acquire, Release},
    },
    time::Duration,
};

use worldports::{AtomicOf, prelude::*};
use worldports_host::Host;

/// Asks a worker to price an SPX quote, in hundredths of a point, and parks until it answers.
fn priced<W: World>(w: &W) -> std::io::Result<Option<u64>> {
    let threads = w.threads();
    let deadline = w.clock().now() + Duration::from_secs(5);
    let answer = Arc::new(AtomicOf::<W, u64>::new(0));
    let (t, theirs, me) = (threads.clone(), Arc::clone(&answer), threads.current());
    let mut worker = threads.spawn("spx-pricer", move || {
        theirs.store(591_225, Release); // publishes the price before the wake
        t.unpark(&me);
    })?;
    while answer.load(Acquire) == 0 {
        if threads.park_by(deadline).is_none() {
            return Ok(None); // the worker never answered in time
        }
    }
    threads.join_by(&mut worker, deadline)?.expect("ended in time").expect("no panic");
    Ok(Some(answer.load(Acquire)))
}

assert_eq!(priced(&Host)?, Some(591_225));
# Ok::<(), std::io::Error>(())
```

Notice the loop around `park_by`: the permit says only "look again", so the condition is the
atomic, and an unpark that lands before the park is kept, not lost.

**A condvar loop, and the alias on `Host`.** A feed thread pushes a quote into a shared book; the
reader waits on a condvar until the book is not empty. The function at the end compiles only
because `AtomicOf<Host, u64>` is `AtomicU64`.

```rust
use std::{
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};

use worldports::{AtomicOf, prelude::*};
use worldports_host::Host;

/// Waits for the first SPX quote a feed thread publishes; `None` if none comes in time.
fn first_quote<W: World>(w: &W) -> Option<f64> {
    let threads = w.threads();
    let deadline = w.clock().now() + Duration::from_secs(5);
    let shared = Arc::new((threads.mutex(Vec::<f64>::new()), threads.condvar()));
    let (t, theirs) = (threads.clone(), Arc::clone(&shared));
    let mut feed = threads
        .spawn("spx-feed", move || {
            let (book, changed) = &*theirs;
            t.lock_by(book, deadline)?.push(5912.25);
            t.condvar_notify_all(changed);
            Some(())
        })
        .ok()?;
    let (book, changed) = &*shared;
    let mut g = threads.lock_by(book, deadline)?;
    while g.is_empty() {
        g = threads.condvar_wait_by(changed, g, deadline)?; // None: the deadline, not holding the lock
    }
    let first = g[0];
    drop(g);
    threads.join_by(&mut feed, deadline).ok()??.ok()??;
    Some(first)
}

assert_eq!(first_quote(&Host), Some(5912.25));

/// Compiles only because the world's atomic on `Host` is std's own type.
fn same(a: AtomicOf<Host, u64>) -> AtomicU64 {
    a
}
assert_eq!(same(AtomicU64::new(7)).into_inner(), 7);
```

Notice that the notify can come before the reader first waits: the reader checks the book under
the lock before it sleeps, so it never waits for a notify that has already happened.

**A held lock answers at once, or at the deadline.** The mutex here is held by the same thread,
which with std's `lock` would hang forever.

```rust
use std::time::Duration;

use worldports::prelude::*;
use worldports_host::Host;

let threads = Host.threads();
let book = threads.mutex(0_u32);
let held = threads.lock(&book).expect("free");
assert!(threads.lock(&book).is_none(), "the look answers at once");

let start = Host.clock().now();
let deadline = start + Duration::from_millis(20);
assert!(threads.lock_by(&book, deadline).is_none(), "the wait ends at its deadline");
assert!(Host.clock().now() >= deadline);

drop(held);
assert!(threads.lock(&book).is_some(), "free again");
```

Notice that the self-deadlock became a `None` after 20 ms. The program decides what to do next,
and the test does not hang.

**Seeing a detached thread and a kept one.** A kernel that records [`Leaked`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.Leaked.html) reports, under
`Host`'s parts, sees both paths of section 3f.

```rust
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use worldports::{Leak, Reach, prelude::*};
use worldports_host::{Host, Kernel, Leaked, RawCall, SiteObserver, SystemClock};

/// Makes every call for real, and records each resource reported as kept.
#[derive(Clone, Default)]
struct Leaks(Arc<Mutex<Vec<String>>>);

impl SiteObserver for Leaks {}

// SAFETY: every call is `Linux`'s own; this kernel only records the leak reports.
unsafe impl Kernel for Leaks {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn leak(&self, resource: Leaked<'_>) {
        self.0.lock().expect("not poisoned").push(format!("{resource:?}"));
    }
}

let leaks = Leaks::default();
let w: Host<SystemClock, Leaks> = Host::with_kernel(leaks.clone());
let threads = w.threads();
let deadline = w.clock().now() + Duration::from_secs(5);

let t = threads.clone();
let waiting = threads.spawn("spx-waiting", move || {
    t.park_by(deadline);
})?;
let wake = threads.thread_of(&waiting);
drop(waiting); // still parked: detached, and reported
threads.spawn("spx-kept", || ())?.leak(); // kept on purpose
threads.unpark(&wake);

assert_eq!(
    *leaks.0.lock().expect("not poisoned"),
    [r#"Detached { name: "spx-waiting" }"#, r#"Thread { name: "spx-kept" }"#]
);
# Ok::<(), std::io::Error>(())
```

Notice that the kept thread is reported even though it may already have ended: `leak` reports the
program's intent, and a drop reports only a thread that was still running.

-----

## 5. Guarantees and limits

**Guaranteed:**

- Every wait of the part has a deadline on the world's clock and answers `None` when it passes;
  `join` and `lock` never wait.
- Every `_by` form looks once more after its futex wait times out, so what landed as the wait
  ended is answered. `condvar_wait_by` passes a notify that landed then on to another waiter and
  answers `None`; the caller rechecks its condition.
- On `Host`, `AtomicOf<Host, V>` is std's atomic type, and the part's mutex has std's
  uncontended path; `spin_hint` is a bare `pause`.
- The mutex does not poison; a thread's panic is read from `join_by`.
- An unpark before a park is kept.
- A dropped handle of a running thread is reported as `Leaked::Detached`, a kept one as
  `Leaked::Thread`. In a forked child a dropped handle reports nothing, since its thread is not
  there (chapter [16](16-fork.md)).
- In a forked child, `join` and `join_by` on a handle the parent made answer `Forked`
  (chapter [16](16-fork.md)).

**Not guaranteed:**

- **No fairness between waiters.** The mutex goes to whichever waiter the kernel wakes first; a
  thread can lose the race many times before its deadline.
- **No poisoning.** A panic while holding a lock leaves the value as the panicking thread left
  it; the program reads the panic from `join_by` and decides whether the value is still good.
- **A condvar can wake with no notify**, in every world. Always loop.
- **Weak memory is not tested by a world.** The part gives you std's orderings, and a simulator
  shows only runs in which every thread sees every store in one order (chapter
  [15](15-simulation.md) section 5); an ordering bug is found by Loom, a model checker or a litmus test.
- **Library threads of class (a)** run outside every world, on `Host` as anywhere.
- **The join's deadline needs the thread's pidfd.** If the process is out of descriptors when
  the thread starts, `join_by` falls back to std's `join` once the thread's Rust code has ended,
  and can overrun its deadline by as long as the thread's C destructors run.

-----

## 6. Checklist

- Every thread is started with `w.threads().spawn`, never `std::thread::spawn`, and named in at
  most 15 bytes.
- Every wait (`join_by`, `lock_by`, `park_by`, `condvar_wait_by`, `barrier_wait_by`) has a
  deadline, and the `None` branch does something deliberate: back off, report, or give up.
- Shared counters and flags are `AtomicOf<W, V>` (or `AtomicBoolOf<W>`, `AtomicPtrOf<W, T>`) in
  an `Arc` or a field, never a `static` std atomic.
- Locks and condvars are the world's (`MutexOf<W, T>`, `CondvarOf<W>`), and every condvar wait is
  inside a loop that re-checks its condition.
- Every `park_by` sits in a loop over the real condition.
- Every handle is joined, or kept on purpose with `.leak()`; a test world that counts
  `Leaked::Detached` reports sees none.
- A library thread that runs your code is started through the world, never by a configuration
  key that starts one behind it.

-----

## 7. Further reading

- docs.rs: [`Threads`](https://docs.rs/worldports/0.3.0/worldports/trait.Threads.html),
  [`AtomicWord`](https://docs.rs/worldports/0.3.0/worldports/trait.AtomicWord.html),
  [`AtomicOf<W, V>`](https://docs.rs/worldports/0.3.0/worldports/type.AtomicOf.html),
  [`MutexOf<W, T>`](https://docs.rs/worldports/0.3.0/worldports/type.MutexOf.html),
  [`NoThreads`](https://docs.rs/worldports/0.3.0/worldports/struct.NoThreads.html),
  [`LibcThreads`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcThreads.html),
  [`Leaked`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.Leaked.html),
  [`Leak`](https://docs.rs/worldports/0.3.0/worldports/trait.Leak.html).
- In this guide: [02 The waiting rule](02-waiting.md); [03 Time](03-time.md) for the clock the
  deadlines are read on; [15 Simulation](15-simulation.md) for scheduling points;
  [16 Fork](16-fork.md); [12 Staying in the world](12-staying-in-the-world.md) for the lints.
- Linux: [`futex(2)`](https://man7.org/linux/man-pages/man2/futex.2.html) and
  [`pidfd_open(2)`](https://man7.org/linux/man-pages/man2/pidfd_open.2.html) (its
  `PIDFD_THREAD` flag); Ulrich Drepper's
  [*Futexes Are Tricky*](https://www.akkadia.org/drepper/futex.pdf) for the three-state mutex.
- Memory ordering: std's [`atomic` module](https://doc.rust-lang.org/std/sync/atomic/index.html)
  and Mara Bos's [*Rust Atomics and Locks*](https://marabos.nl/atomics/).
