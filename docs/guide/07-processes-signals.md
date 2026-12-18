# Processes and signals: other programs, and the kernel's interruptions

This chapter covers two parts of a world that deal with other processes. `Processes`
(`w.processes()`) starts another program, or a copy of this one, as a *child*, talks to it through
pipes, and learns how it ended. `Signals` (`w.signals()`) turns the kernel's small numbered
interruptions (`SIGTERM`, `SIGHUP`) into something a program can wait for, and sends them. Both
follow the waiting rule of chapter [02](02-waiting.md): a plain call never blocks, and a `_by` call
waits until a deadline on the world's clock.

-----

## 1. The problem

Some terms first.

| Term | Meaning |
|---|---|
| **process** | a running program, with its own memory, descriptors and threads |
| **child** | a process this one started; this one is its **parent** |
| **PID** | a process's number. The kernel hands a number out again once its process is gone (*PID reuse*) |
| **exit status** | how a process ended: an exit code (0 to 255) or the signal that killed it |
| **zombie** | a child that has ended but whose status nobody has collected yet; it still holds a slot in the kernel's process table |
| **reap** | to collect a child's status (`waitid(2)`), which frees its slot. The kernel hands the status out exactly once |
| **pidfd** | a descriptor that names one process. Unlike a PID it is never reused: a call through it reaches the process it was made for, or fails. It becomes readable when the process ends |
| **pipe** | a one-way byte channel in the kernel, with a write end and a read end. Linux holds 64 KiB in one by default ([`pipe(7)`](https://man7.org/linux/man-pages/man7/pipe.7.html)) |
| **signal** | a numbered interruption the kernel delivers to a process: `SIGTERM` (15, "please stop"), `SIGHUP` (1, "reload"), `SIGKILL` (9, cannot be caught) |
| **disposition** | what a process does when a signal arrives: its default action (for most signals, end the process), ignore it, or run a *handler* |
| **handler** | a function the kernel runs on some thread of the process, at whatever instruction that thread was on |
| **async-signal-safe** | an operation a handler may make: an atomic load or store, a `write(2)`. No allocation, no lock, no logging |
| **signal mask** | the signals a thread has *blocked*: a blocked signal waits, pending, until the thread unblocks it |
| **eventfd** | a kernel counter with a descriptor: writing adds to it, and it is readable while it is above zero |

Starting a helper looks simple in `std`:

```text
let out = std::process::Command::new("spx-snapshot").output()?;   // blocks until it ends
```

That one line hides several doors a test cannot hold, and some hide real failures:

- **It waits with no deadline.** A snapshot tool that hangs on a stalled disk hangs the program
  that called it. A test cannot make the helper hang, and could not stop it if it did.
- **A PID names whoever has it now.** A program that keeps a helper's PID and later sends it
  `SIGTERM` may signal an unrelated process that took the number after the helper ended.
- **Two waiters race for one status.** A supervisor thread and a shutdown thread each call
  `waitid` on one helper. The kernel gives the status to one of them; the other gets `ECHILD`,
  "this was never your child", and the shutdown path logs a lost process instead of its exit code.
- **A dropped handle leaves the process running.** `std::process::Child` does not kill on drop. A
  snapshot tool started at each roll and forgotten when the program moves on is still running at
  the next roll, and two of them write the same file. One that has ended but is never reaped stays
  a zombie for the life of the service.
- **A signal is an interruption, not a message.** The operator's `SIGTERM` at the end of the day
  ends the program at whatever instruction it was on, with the SPX book half flushed. A handler
  that tries to do the flush may not take a lock or allocate, so it can do almost nothing useful.
  The kernel's own answer, `signalfd`, works only for a signal blocked in *every* thread, including
  the threads libraries started before the program could block it; in any thread that has it
  unblocked, the default action runs and the process ends.

None of it can be tested either: a unit test cannot deliver `SIGTERM` at the instruction that
hurts, or make a helper exit 7, unless the program reaches those doors through its world.

-----

## 2. The idea: a child is a pidfd, a signal is a descriptor

Two rules carry the whole chapter.

**A child is a pidfd.** Every call that acts on a child takes the child's handle, never a number
the kernel may give to someone else. The handle is readable when the child ends, so a poller can
wait for it beside its pipes and the program's sockets.

**A subscription to a signal is a descriptor.** Subscribing takes the signal over: it no longer
ends the program, and the subscription becomes readable each time the signal arrives. A signal is
then one more thing one wait can hold.

```text
   one wait (poll_by / a poller) over descriptors
   ┌───────────────────────────────────────────────────────────────┐
   │  the child (its pidfd)    readable when the helper has ended  │
   │  its stdout pipe          readable when it printed something  │
   │  a SIGTERM subscription   readable when the operator asked    │
   │  the quote socket         readable when a quote arrived       │
   └───────────────────────────────────────────────────────────────┘
          whichever comes first wakes the program, at a line it chose
```

The analogy is a front desk with one bell. A courier's delivery, a phone call and the fire alarm
each ring the same bell, and the person at the desk deals with whichever came, in their own time,
rather than being pulled out of their chair mid-sentence.

-----

## 3. How worldports does it: children

### 3a. `Command`: what a child runs, as plain data

A [`Command`](https://docs.rs/worldports/0.3.0/worldports/struct.Command.html) is a value with
public fields: the program, its arguments, its environment (the world's `Env` part's variables,
with `set` and `remove`; on `Host` the process's own, in a `parts!` world with a replaced `env` the
replaced one; chapter [10](10-other-parts.md), section 3g),
its directory, its three standard streams, its process group, a parent-death signal, and
`drop_within`, how long dropping its handle waits for it. A program writes the fields it cares
about and takes the rest from `Command::new`. With the `serde` feature it deserialises key for
key (from YAML, say, with a serde format crate).

Rules, each with what goes wrong without it:

- **The program is run directly, never through a shell.** A command line pasted together from an
  SPXW strike list read from a file would let a malformed list run another program.
- **A name with no `/` is searched on the `PATH` of the child's environment**, through the world,
  and a missing program is `NotFound` before anything runs. A search on the parent's real `PATH`
  would be wrong for a command that sets its own, and invisible to a simulated world.
- **Only the standard streams and the descriptors passed in `pass` cross into the child**, each at
  the number its [`ChildFd`](https://docs.rs/worldports/0.3.0/worldports/struct.ChildFd.html) names
  (3 or above, each once). Without it, a descriptor a C library opened without close-on-exec keeps
  a socket or a pipe open in a program that knows nothing of it.
- **The child starts with every signal at its default and an empty mask.** The kernel's `execve`
  resets only *caught* signals and keeps *ignored* ones, and Rust's runtime ignores `SIGPIPE`.
  Without the full reset, a filter writing into a closed pipe would loop on `EPIPE` errors instead
  of ending quietly.
- **The waits have deadlines.** A [`Stdio::Pipe`](https://docs.rs/worldports/0.3.0/worldports/enum.Stdio.html)
  gives the parent a non-blocking end (in
  [`ChildPipes`](https://docs.rs/worldports/0.3.0/worldports/struct.ChildPipes.html)), read with the
  waiting rule: `read` answers `Ok(None)` for "nothing yet" and `Ok(Some(0))` at end of file;
  `read_by` waits until a deadline.

### 3b. Spawning, and learning how it ended

[`Processes::spawn`](https://docs.rs/worldports/0.3.0/worldports/trait.Processes.html#tymethod.spawn)
starts the command and answers the child and the parent's pipe ends. Its second argument, `pass`,
is the list of extra descriptors to hand the child, each a `ChildFd` naming the number it gets
there; `&[]` passes none. On `Host`
([`LibcProcesses`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcProcesses.html))
it is one `pidfd_spawn(3)`, glibc's `posix_spawn` that answers a pidfd.

`wait` answers the child's [`ExitStatus`](https://docs.rs/worldports/0.3.0/worldports/enum.ExitStatus.html)
if it has ended (and reaps it), or `Ok(None)` while it runs; `wait_by` waits until a deadline.
After a `Some`, every later call answers the same status. `pid` answers the number the child had
at its start, kept for logs; nothing that acts on a child takes it.

A child's handle holds a small state word, so that exactly one waiter reaps and every waiter
learns the status:

```text
                     spawn / fork_worker_by
      (none) ────────────────────────────────► running ◄────────────────────────┐
                                                 │                              │
              a waiter wins one compare-and-swap │      waitid said "not yet":  │
              running → reaping (the loser never │      the winner puts the     │
              calls waitid: `wait` answers       │      word back               │
              Ok(None), `wait_by` waits on the   ▼                              │
              word with its deadline)          reaping ─────────────────────────┘
                                                 │
              waitid answers the status; or ECHILD (someone else reaped it:
              SIGCHLD ignored, a library's waitpid(-1)), and the status is
              read back from the pidfd (PIDFD_GET_INFO)
                                                 ▼
                                               reaped ── every wait answers the kept status

   drop of a child not yet reaped:
       SIGKILL through the pidfd ─► wait up to `drop_within` (1 s) for it to end
           ├─ it ended: reap it              (no zombie is left behind)
           └─ it did not (stuck in a driver): leak the pidfd, report the leak
```

Without the state word, the supervisor and shutdown threads of section 1 would race for the
kernel's one copy of the status. Without the kill on drop, a forgotten helper outlives its handle;
to keep one running on purpose, the program calls `.leak()` on the handle (the
[`Leak`](https://docs.rs/worldports/0.3.0/worldports/trait.Leak.html) trait every resource
implements: keep this open for the rest of the process, on purpose, where a world that counts its
resources can see it), and nobody reaps it.

### 3c. Workers: a copy of this program, started safely

A *worker* runs a function of this program in a child, rather than another program.
`fork_worker_by::<M>(&req, deadline)` starts one: `M` is a type implementing
[`WorkerMain<P>`](https://docs.rs/worldports/0.3.0/worldports/trait.WorkerMain.html), whose `main` is
the worker's entry, and the [`WorkerRequest`](https://docs.rs/worldports/0.3.0/worldports/struct.WorkerRequest.html)
carries bytes and descriptors. The answer is a child like any other, with one output pipe.

- `P` is the processes part the worker is started through (`LibcProcesses` on `Host`): it fixes the
  types the request's descriptors arrive as in the worker.
- `WorkerMain` names the world the worker runs in (`type World`), and its `main` receives that
  world and a [`WorkerStart<P>`](https://docs.rs/worldports/0.3.0/worldports/struct.WorkerStart.html):
  the request's bytes (`data()`) and the worker's own copies of its descriptors.

Forking a program that has many threads is dangerous (chapter [16](16-fork.md)): the child gets a
copy of memory in which other threads may have held locks that nobody will ever release. So
`Host`'s workers come from a **fork server**, a process forked *before `main`*, while the program
still had one thread. The program places its constructor once, with
[`enable_workers!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.enable_workers.html).

```text
  before main (one thread)          main, many threads
  ────────────────────────          ──────────────────────────────────────────────
  program ──fork──► fork server     program ── request (bytes, descriptors) ──► fork server
                    (waits)                                                        │ fork
                                                                                   ▼
                                    program ◄── the worker's pidfd and its ─── worker: M::main
                                                output pipe                  in a fresh Host
```

What follows from that picture:

- **Nothing crosses but the request.** No value of `M` is made; a closure is refused at compile
  time, because it is not a type a program can name. The worker sees the program's statics as they
  were at start-up, so a `OnceLock` set later is unset there.
- **Never send a `Timestamp`.** It is only meaningful in the process that read it: the fork server
  was forked before `main`, so the worker sets its own clock's anchor at its own first read, and
  the same count names another instant there (chapter [03](03-time.md), section 3b). Send a
  deadline as a `Duration`; name a calendar moment with a `WallTime`, which means the same
  instant in every process.
- **A worker's status is always read back from its pidfd.** A worker is the fork server's child,
  not this program's, so this program can never reap it with `waitid`: `wait` reads its status
  from the pidfd (`PIDFD_GET_INFO`, Linux 6.15 or later), as the diagram of section 3b does for a
  child someone else reaped.
- **`WorkerError` says whether a worker may have run.** `Unavailable` (no fork server here),
  `Forked`, `Refused` (none ran) and `Unanswered` (one may have run: do not repeat the request);
  `may_have_run()` answers for each. On `Host` the deadline is checked before the request is sent;
  the exchange after it is not bounded by it.

### 3d. The parent-death signal, and why its path is delicate

`Command::parent_death_signal` asks the kernel to send the child a signal when its parent dies
(`prctl(PR_SET_PDEATHSIG)`). Two facts make it delicate.

First, the kernel's "parent" is the **thread** that started the child, not the process
([`prctl(2)`](https://man7.org/linux/man-pages/man2/prctl.2.html)). A helper started from a pool
thread is signalled when that thread retires, while the program runs on. Start such helpers from a
thread that lives as long as the program.

Second, the child must call `prctl` itself, after it exists and before it runs the program, and
`posix_spawn` has no attribute for it. So `Host` writes the start out by hand: `clone(2)` with
`CLONE_VM | CLONE_VFORK | CLONE_PIDFD`. `CLONE_VM` means the child runs **in the parent's memory**
until `execve`; `CLONE_VFORK` suspends the parent's thread until then. In that window every word
of the parent is the child's word too: its signal table, its locks, its heap. If the parent's
signal handler ran in the child, it would act on the parent's live table as if it were the parent.

```text
 parent thread                             child (shares the parent's memory until execve)
 ─────────────                             ──────────────────────────────────────────────
 1. block every signal
    clone(VM | VFORK | PIDFD) ───────────► starts with every signal blocked (mask inherited)
    (suspended until the child             2. every disposition → default, by raw system call
     calls execve or exits)                3. prctl(PR_SET_PDEATHSIG, sig)
                                              parent already gone?  → raise sig on itself:
                                                                      it stays pending
                                           4. place the descriptors, close the rest,
                                              directory, process group
                                           5. empty the mask ── a pending sig is delivered now,
                                                                under its default: the child ends
                                              execve ─────────► the program runs
 clone returns ◄─────────────────────────
 restore the mask
```

Each step guards against a real failure:

- **Block in the parent, before the clone.** The child has no instruction before the clone has
  finished, so a mask it set itself would always come one instruction too late.
- **Reset dispositions before anything else.** From then on, a signal reaching the child runs its
  default action, never the parent's handler.
- **Check that the parent is still there after the `prctl`.** A parent-death signal set after the
  parent has already died is never sent, and the helper would run its whole end-of-day job as an
  orphan.
- **Empty the mask last.** A child that took a signal's default action half set up (a `SIGTSTP`
  stopping it, say) would leave the parent's thread suspended inside `spawn`.
- **System calls only, through `syscall(3)`.** A C library call that took a lock or touched a
  cache would take or touch the parent's.

Without a parent-death signal, `spawn` is the plain `pidfd_spawn`, where glibc does the same
blocking and resetting for you.

There is one more case for the written-out start. A process that ignores `SIGCHLD` (or sets
`SA_NOCLDWAIT`) keeps no zombies: the kernel reaps each child the moment it ends. `pidfd_spawn`
answers only a pidfd, and a reaped child's pidfd no longer tells its PID (`ESRCH`), so a child
that ends at once (`sh -c "exit 3"`) could be lost between the two. `clone` answers the PID as
its return value, so while the process reaps its children this way `Host` takes the written-out
start for every command. The disposition is read when the start is made.

That read and the start are two steps, and a race is left between them. If another thread turns
auto-reaping on (sets `SIGCHLD` to ignored, or installs an action with `SA_NOCLDWAIT`) after
`spawn` has read "not reaping" and before the child's PID is read, and the child ends at once,
the kernel reaps it first: `spawn` answers an error (`ESRCH`) although the program ran and its
effects happened. The window is a few microseconds and the child must end inside it, but the rule
is simple: **a program must not change the `SIGCHLD` disposition while another thread spawns.**
Set it once at start-up, before any thread starts a child.

-----

## 4. How worldports does it: signals

[`Signals::subscribe(sig)`](https://docs.rs/worldports/0.3.0/worldports/trait.Signals.html#tymethod.subscribe)
answers a subscription. `recv` answers how many deliveries arrived since the last take (at least
one) or `Ok(None)`; `recv_by` waits until a deadline. Standard signals *coalesce*, so two
`SIGHUP`s sent close together may arrive as one: a count means "at least once", never "once per
send".

### 4a. On `Host`: a handler, 64 slots, an eventfd per slot

[`LibcSignals`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcSignals.html)
keeps a table of 64 slots for the whole process. Each slot has a word (free, reserved, or claimed
for one signal with a count) and an eventfd. The handler, installed at a signal's first
subscription, does only async-signal-safe work:

```text
  a SIGTERM arrives, on any thread                  the program, later, at a line it chose
  ───────────────────────────────                   ──────────────────────────────────────
  handler:                                          recv(&sub):
    is this table this process's?  (fork guard)       1. drain the slot's eventfd
    for each slot claimed for SIGTERM:                2. take the count: 0 → Ok(None)
      count += 1        (one compare-and-swap)                         n → Ok(Some(n))
      write 1 to the slot's eventfd ──────────────►  the subscription (the eventfd) is
                                                      readable to poll_by / a poller
```

The orders are chosen so that no delivery is lost or misdelivered:

- **The check "claimed for `SIGTERM`" and the bump are one compare-and-swap.** Done in two steps,
  the slot could be released and claimed for `SIGHUP` in between, and the `SIGHUP` subscription
  would wake for a `SIGTERM`.
- **The count is bumped before the eventfd is written,** so a subscriber woken by the write finds
  the count; and **a take drains before it takes,** so a delivery between the two leaves the
  eventfd readable. Either order reversed strands a delivery until the next signal.
- **An eventfd is never closed in its own process, only drained.** The handler may still be
  writing to a released slot; a closed number could be reused by a socket, and the handler would
  write eight bytes into it.
- **The handler is installed before the first claim and never removed.** A signal arriving in
  between would otherwise run its default action and end a program that has subscribed. So once
  subscribed to, a signal stays caught for the life of the process; with no subscription it is
  dropped.

Because a handler, not `signalfd`, does the work, a subscription works whatever any thread's mask
is, including threads a library started. In a process forked from this one, the handler first
checks a guard word on a page the kernel wipes in every forked child, and touches nothing until the
child's first `subscribe` resets the table (chapter [16](16-fork.md)).

### 4b. What `Signals` refuses, and why

| Call | Refused with | Why |
|---|---|---|
| `subscribe(KILL)`, `subscribe(STOP)` | `InvalidInput` | the kernel never lets a process catch them |
| `subscribe(SEGV)`, `BUS`, `FPE`, `ILL` | `InvalidInput` | a fault signal is a crash at an instruction, not a message to read later |
| any call with signal 32 or 33 | `InvalidInput` | glibc keeps them for itself: 32 cancels threads, 33 makes every thread change its user ID together. Sent to a thread, 32 cancels it; sent before glibc has installed its handler, either ends the process |
| `subscribe(sig)` when another handler owns `sig` | `AlreadyExists` | replacing a library's handler would break the library silently |
| `ignore(sig)` of a subscribed signal | `AlreadyExists` | ignoring would remove the handler every subscription relies on |
| a 65th live subscription | `QuotaExceeded` | the table is 64 slots, fixed, so the handler never allocates |

To signal a child, use `pidfd_send_signal(&child, sig)`, which cannot reach a process that took
the child's number later; `kill`, `killpg` and `tgkill` take a `Pid`, a `Pgid` and a `Tid` for the
other cases. A program that needs a handler of its own uses the `unsafe` `sigaction`, whose
`# Safety` section states what its handler may do. To ask before subscribing what the process
does with a signal now, call
[`disposition(sig)`](https://docs.rs/worldports/0.3.0/worldports/trait.Signals.html#tymethod.disposition):
its default action, ignored, or a handler. A program started under `nohup` finds `SIGHUP`
ignored, and should leave it so rather than subscribe.

-----

## 5. Usage

**Running a program and reading what it printed.** Spawn with a piped stdout, read until end of file,
then learn how it ended. Each wait has the same deadline.

```rust
use std::{io, time::Duration};

use worldports::{Command, ExitStatus, Processes, Stdio, prelude::*};

/// Runs `cmd`, and answers what it printed and how it ended.
fn run<W: World>(w: &W, cmd: &Command) -> io::Result<(Vec<u8>, Option<ExitStatus>)> {
    let p = w.processes();
    let deadline = w.clock().now() + Duration::from_secs(10);
    let (child, pipes) = p.spawn(cmd, &[])?;
    let out = pipes.stdout.expect("stdout was asked for as a pipe");
    let (mut text, mut buf) = (Vec::new(), [0u8; 256]);
    // `Some(0)` is end of file, `None` the deadline: either ends the loop.
    while let Some(n) = p.read_by(&out, &mut buf, deadline)?.filter(|&n| n > 0) {
        text.extend_from_slice(&buf[..n]);
    }
    Ok((text, p.wait_by(&child, deadline)?))
}

let w = worldports_host::Host;
let quote = Command {
    args: vec!["%s %s\n".into(), "SPXW".into(), "6050.25".into()],
    stdout: Stdio::Pipe,
    ..Command::new("printf")
};
assert_eq!(run(&w, &quote)?, (b"SPXW 6050.25\n".to_vec(), Some(ExitStatus::Exited(0))));

let failing = Command { stdout: Stdio::Pipe, ..Command::new("false") };
assert_eq!(run(&w, &failing)?.1, Some(ExitStatus::Exited(1)));

let missing = Command::new("spx-no-such-tool");
assert_eq!(w.processes().spawn(&missing, &[]).map(drop).unwrap_err().kind(), io::ErrorKind::NotFound);
# Ok::<(), io::Error>(())
```

Notice that `printf` was found on `PATH` by name, that a failed run is an `ExitStatus`, not an
error, and that a missing program is `NotFound` before anything starts.

**One wait over a child and a signal.** The program waits for whichever comes first, the helper's end
or the operator's request, with one `poll_by`.

```rust
use std::{io, time::Duration};

use worldports::{Command, Interest, PollEntry, Processes, Readiness, Signal, Signals, prelude::*};

let w = worldports_host::Host;
let (p, s, os) = (w.processes(), w.signals(), w.os());
let stop = s.subscribe(Signal::USR1)?; // stands in for the operator's SIGTERM
let (helper, _) = p.spawn(&Command { args: vec!["0.2".into()], ..Command::new("sleep") }, &[])?;
let deadline = w.clock().now() + Duration::from_secs(10);

let mut both = [PollEntry::new(&helper, Interest::READABLE), PollEntry::new(&stop, Interest::READABLE)];
os.poll_by(&mut both, deadline)?.expect("something before the deadline");
assert!(both[0].readiness.contains(Readiness::READABLE)); // the helper ended first
assert!(both[1].readiness.is_empty());
assert!(p.wait(&helper)?.is_some()); // so a plain `wait` has its status at once

s.raise(Signal::USR1)?;
s.raise(Signal::USR1)?;
let mut one = [PollEntry::new(&stop, Interest::READABLE)];
os.poll_by(&mut one, deadline)?.expect("the request before the deadline");
let n = s.recv(&stop)?.expect("a delivery");
assert!(n.get() >= 1); // two sends, "at least once": they may have coalesced
assert_eq!(s.recv(&stop)?, None); // taken; nothing until the next one
# Ok::<(), io::Error>(())
```

Notice that the child and the subscription sit in one list as plain descriptors, and that the
program learns of the signal at the `poll_by` it chose, not in the middle of whatever it was
doing.

**Signalling a child through its handle, and the refusals of section 4b.**

```rust
use std::{io, time::Duration};

use worldports::{Command, ExitStatus, Processes, Signal, Signals, prelude::*};

let w = worldports_host::Host;
let (p, s) = (w.processes(), w.signals());
let cmd = Command { args: vec!["30".into()], parent_death_signal: Some(Signal::TERM), ..Command::new("sleep") };
let (helper, _) = p.spawn(&cmd, &[])?;
assert_eq!(p.wait(&helper)?, None); // still running: a plain wait never waits

s.pidfd_send_signal(&helper, Signal::TERM)?;
let deadline = w.clock().now() + Duration::from_secs(10);
assert_eq!(p.wait_by(&helper, deadline)?, Some(ExitStatus::Signalled(Signal::TERM)));

let refused = |r: io::Result<()>| r.unwrap_err().kind();
assert_eq!(refused(s.subscribe(Signal::KILL).map(drop)), io::ErrorKind::InvalidInput);
assert_eq!(refused(s.subscribe(Signal::SEGV).map(drop)), io::ErrorKind::InvalidInput);
assert_eq!(refused(s.kill(w.os().getpid(), Signal::from_raw(32))), io::ErrorKind::InvalidInput);
# Ok::<(), io::Error>(())
```

Notice that the helper was started down the written-out path of section 3d (it has a parent-death
signal) and behaves like any other child, and that signal 32 is refused before it reaches the
kernel.

**A worker, started from the fork server.** This example is compiled as a program of its own
(`standalone_crate`), because `enable_workers!` places a constructor in the binary it is part of.

```rust,standalone_crate
use std::time::Duration;

use worldports::{Processes, WorkerMain, WorkerRequest, WorkerStart, prelude::*};
use worldports_host::{Host, LibcProcesses};

worldports_host::enable_workers!();

/// Prices one SPXW expiry in a worker: here, it prints the expiry it was given.
struct PriceExpiry;

impl WorkerMain<LibcProcesses> for PriceExpiry {
    type World = Host;
    fn main(_w: &Host, start: WorkerStart<LibcProcesses>) {
        println!("priced {}", String::from_utf8_lossy(start.data()));
    }
}

let p = Host.processes();
let deadline = Host.clock().now() + Duration::from_secs(10);
let request = WorkerRequest::new(b"SPXW 2026-12-18");
let (worker, pipes) = p.fork_worker_by::<PriceExpiry>(&request, deadline)?.expect("started before the deadline");
let out = pipes.stdout.expect("a worker's output pipe");
let (mut text, mut buf) = (Vec::new(), [0u8; 64]);
while let Some(n) = p.read_by(&out, &mut buf, deadline)?.filter(|&n| n > 0) {
    text.extend_from_slice(&buf[..n]);
}
assert_eq!(text, b"priced SPXW 2026-12-18\n");
assert!(p.wait_by(&worker, deadline)?.is_some());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Notice that `PriceExpiry` is only a name: no value of it exists, and the worker got the expiry as
bytes.

-----

## 6. Guarantees and limits

**worldports promises:**

- A plain call (`wait`, `read`, `write`, `recv`) never blocks; each `_by` form waits until its
  deadline on the world's clock and answers "nothing yet" there, never an error.
- Every call that acts on a child goes through its pidfd. Exactly one waiter reaps a child, every
  waiter learns its status, and a status the kernel or another reaper took is read back from the
  pidfd.
- Dropping a child that has not been reaped kills it and reaps it within `drop_within`; past that
  bound the handle is leaked and the leak reported, rather than the dropping thread hung.
- A child starts with only the descriptors it was given, every signal at its default and an empty
  mask, on either start path.
- A subscription sees every delivery of its signal (as a count), whatever any thread's signal
  mask; one signal's delivery never wakes another signal's subscription.
- In a process forked from this one, a child handle and a subscription answer `Forked`, and their
  drop leaves the parent's process and table alone (chapter [16](16-fork.md)).

**It does not:**

- Wait for "any child" or a whole process group. `waitid(P_PGID)` and `waitpid(-1)` would reap a
  child behind its handle's back; put the children in one poller instead (chapter
  [02](02-waiting.md), section 4).
- Give one delivery per send. Standard signals coalesce in the kernel.
- Restore a signal's default action after its last subscription drops: it stays caught, and is
  dropped.
- Tie a parent-death signal to the process: the kernel ties it to the spawning thread.
- Survive a change of the `SIGCHLD` disposition during a `spawn` on another thread: a thread that
  turns auto-reaping on between `spawn`'s read of it and the start can make `spawn` answer an
  error although the program ran (section 3).
- Bound the exchange with the fork server after the request is sent (on `Host`), or let a worker
  see statics set after start-up.
- Read a worker's status on a device kernel older than 6.15 (`PIDFD_GET_INFO`): there `wait`
  answers `Unsupported` carrying `BelowFloor` (chapter [08](08-heterogeneous.md)).

-----

## 7. Checklist

- Every child is waited for with `wait_by` and a deadline, or put in a poller; none is left to a
  plain `wait` in a loop.
- No code keeps a child's PID to signal it later: it signals through the child's handle.
- A helper whose output nobody reads has `Stdio::Null`, so a full 64 KiB pipe never stops it.
- A helper with a parent-death signal is started from a thread that lives as long as the
  program.
- Nothing crosses to a worker but its request's bytes and descriptors, and no `Timestamp` is
  among the bytes.
- Shutdown is a subscription in the main wait, not a handler; a received count is read as "at
  least once".
- A program that honours `nohup` reads `disposition(Signal::HUP)` (what the process does with the
  signal now: its default, ignored, or a handler) before subscribing, and leaves an ignored
  `SIGHUP` ignored.

-----

## 8. Further reading

- docs.rs: [`Processes`](https://docs.rs/worldports/0.3.0/worldports/trait.Processes.html),
  [`Command`](https://docs.rs/worldports/0.3.0/worldports/struct.Command.html),
  [`WorkerMain`](https://docs.rs/worldports/0.3.0/worldports/trait.WorkerMain.html),
  [`WorkerError`](https://docs.rs/worldports/0.3.0/worldports/enum.WorkerError.html),
  [`Signals`](https://docs.rs/worldports/0.3.0/worldports/trait.Signals.html),
  [`LibcProcesses`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcProcesses.html),
  [`LibcSignals`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcSignals.html),
  [`enable_workers!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.enable_workers.html).
- In this guide: [02 The waiting rule](02-waiting.md) for the waiting rule, `poll_by` and the
  poller; [16 Fork](16-fork.md) for
  what a forked child must not touch; [17 Conformance](17-conformance.md) for the processes and
  signals cases a world must pass.
- Man pages: [`pidfd_open(2)`](https://man7.org/linux/man-pages/man2/pidfd_open.2.html),
  [`waitid(2)`](https://man7.org/linux/man-pages/man2/waitid.2.html),
  [`clone(2)`](https://man7.org/linux/man-pages/man2/clone.2.html),
  [`prctl(2)`](https://man7.org/linux/man-pages/man2/prctl.2.html) (`PR_SET_PDEATHSIG`),
  [`signal(7)`](https://man7.org/linux/man-pages/man7/signal.7.html),
  [`signal-safety(7)`](https://man7.org/linux/man-pages/man7/signal-safety.7.html),
  [`eventfd(2)`](https://man7.org/linux/man-pages/man2/eventfd.2.html),
  [`nptl(7)`](https://man7.org/linux/man-pages/man7/nptl.7.html) for glibc's two reserved
  signals.
