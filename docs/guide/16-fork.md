# Fork safety: what a forked child may touch

This chapter is about `fork` in a program that has threads: why it is dangerous, which of
worldports' handles notice that they are in a forked child and what they do there, and what a
program must still do for itself. It builds on chapter [13](13-threads.md) (threads and locks)
and chapter [14](14-cells.md) (the cells' fork generation). Starting child processes the safe
way, with `spawn` and workers, is chapter [07](07-processes-signals.md).

-----

## 1. The problem

**`fork`** is the Linux call that copies a process. Some terms:

- The **parent** calls `fork`; the **child** is the copy. Both return from the same call: the
  parent gets the child's process id, the child gets 0.
- The child gets a copy of the parent's **memory** (heap, stacks, statics), made lazily: pages
  are shared until one side writes, then copied (**copy-on-write**).
- The child gets a copy of the parent's **descriptor table**, and each copied descriptor names
  the *same* kernel object as the parent's: the same socket, the same epoll instance, the same
  pidfd. Closing the child's copy does not close the parent's, but anything done *through* it
  acts on the shared object.
- The child has **one thread**: a copy of the thread that called `fork`. Every other thread of
  the parent is simply absent, wherever it was.

So the child holds a perfect photograph of the parent's data structures, while half of what they
describe is gone or shared:

```text
  parent at the fork                          child just after
  ──────────────────                          ────────────────
  thread A  (calls fork)                      thread A  (a copy)
  thread B  holds mutex M, is in a cell's     (no thread B)
            init, owns a join handle
  mutex M:  word = "held"                     mutex M:  word = "held"   nobody will release it
  ring R:   queues mapped, shared with        ring R:   the same queues, shared three ways now
            the kernel
  poller P: epoll fd 7                        poller P: fd 7, the SAME epoll instance
  child C:  pidfd 9 of a helper process       child C:  pidfd 9, the SAME helper
  signal table: eventfds 11, 12               signal table: fds 11, 12, the SAME eventfds
```

Each row on the right is a real failure:

- **A lock held by a thread that vanished.** The child's first `lock` of `M` waits for thread B
  to release it. Thread B is not there; with std's `lock`, the child waits forever.
- **A shared ring.** An io_uring ring (chapter [06](06-ring.md)) is two queues mapped into
  memory and shared with the kernel. The child's copy of the ring handle pushes requests into the
  parent's submission queue and reaps the parent's completions, so the parent loses results it
  is waiting for. Even dropping it does harm: a completion dropped in the child would unregister
  the parent's accepted socket from the ring.
- **A shared epoll instance.** The child's `epoll_ctl` through `P` changes the parent's interest
  list: the parent stops being told about a socket the child removed.
- **A shared child process.** Dropping `C` in the child would kill the parent's helper through
  the inherited pidfd and reap it, racing the parent's own wait.
- **A join of a thread that is not there.** The child's copy of B's join handle waits for B to
  end; B will never run in the child.
- **A signal handler writing into reused descriptors.** A daemon forks, closes its descriptors
  and opens its log, which the kernel puts on the lowest free number: 11, an eventfd number in
  the copied signal table. A signal then arrives in the child, the inherited handler writes eight
  bytes to "its eventfd" 11, and the log has eight stray bytes. Or, with 11 still open, the
  handler wakes the *parent's* subscriber for a signal sent to the child.
- **A double close.** The same daemon's log may land on number 7, the copied poller's number,
  after the daemon closed everything. When the copied poller is later dropped, its destructor
  closes "its" descriptor 7: the log. A destructor that closes by number is only safe in the
  process whose table it was written for.

None of these is a bug in the code that runs in the child; each is a handle that does not know
it has been copied.

-----

## 2. The idea

**A handle whose drop or bookkeeping acts on state the parent still drives carries a fork
guard, and in a child it refuses.** A **fork guard** is a tiny value made with the handle, which
can answer one question cheaply and correctly from anywhere, a destructor included: *has the
process that made me forked since?*

The guard works by a page the kernel wipes:

```text
  at load: one private page, madvise(MADV_WIPEONFORK)        the kernel zeroes it in every
  holding the process's token, say 41                         child that gets its own memory

  guard made in the parent:  born = 41
     parent: page reads 41 ── 41 == born ──► not forked
     child:  page reads 0  ── the child's first guard draws a new token, 42
                           ── 42 != born ──► forked
```

The check is a couple of loads and a compare, cheap enough for every call and safe inside a signal
handler. Because the kernel does the wiping, the guard sees *every* fork that copies memory:
glibc's `fork`, glibc's `_Fork` (which runs no fork handlers), and a raw `clone` without
`CLONE_VM`. A child that *shares* its parent's memory (`vfork`, `clone` with `CLONE_VM`) is not
seen, since nothing was copied; such a child may only `exec` a new program or `_exit`.

This is not the only wiped page in a process. The fork guard's token lives on its own page; the
cells' fork generation (section 3c, chapter [14](14-cells.md)) and the signal table's guard
(chapter [07](07-processes-signals.md)) each keep theirs on a separate page of the same kind. They
work the same way, and they never share a word.

Which handles carry a guard:

```text
  Does dropping the handle, or using it, act on a kernel object or memory
  that the parent is still driving?
     │
     ├─ yes ─ the ring, the poller, a child process, a signal subscription,
     │        a thread's join handle
     │        → carries the world's fork guard:
     │          every call answers Forked; its drop does not touch the parent's state
     │
     └─ no ── a plain socket, pipe, eventfd or file: shared as Unix always shares them
              a thread to unpark: unparking in the child wakes nobody, harmlessly
              → no guard: ordinary Unix rules apply
```

-----

## 3. How worldports does it

### 3a. `ForkGuard`, `Forked`, `ChildSafe`

[`ForkGuard`](https://docs.rs/worldports/0.3.0/worldports/trait.ForkGuard.html) is the guard's trait, with [`is_forked`](https://docs.rs/worldports/0.3.0/worldports/trait.ForkGuard.html#tymethod.is_forked), [`check`](https://docs.rs/worldports/0.3.0/worldports/trait.ForkGuard.html#method.check) (`Err(Forked)` in a child) and
[`assert`](https://docs.rs/worldports/0.3.0/worldports/trait.ForkGuard.html#method.assert) (panics with a [`Forked`](https://docs.rs/worldports/0.3.0/worldports/struct.Forked.html) payload). A world's guard is its `Os` part's associated
type, [`ForkGuardOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.ForkGuardOf.html), made by [`Os::fork_guard`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#tymethod.fork_guard), so every part of one world uses the same
guard. On `Host` it is [`HostForkGuard`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.HostForkGuard.html), four bytes, a thin wrapper over the
guard of [`childsafe`](https://crates.io/crates/childsafe), a small fork-detection crate published
on crates.io.

*Why the world's guard, not a global function:* a simulated world without a scheduler can model
a fork by moving a generation counter of its own, and its guard reads that counter, so a test
reaches a handle's after-fork branch without forking at all. (`ForkGuard`'s own documentation
has such a guard.)

[`ChildSafe<T, G>`](https://docs.rs/worldports/0.3.0/worldports/struct.ChildSafe.html) wraps a value of your own in a guard: `get` and `get_mut` answer
`Err(Forked)` in a child, `Deref` panics there, and its drop in a child **forgets** the value
instead of dropping it, since the child's copy stands for the parent's resources.

### 3b. The guarded handles of `Host`

| Handle | Danger in a child | In a forked child |
|---|---|---|
| `LibcRing`, and each completion it lends | its queues are shared with the parent and the kernel | every call answers `Forked`; the ring's drop does nothing (its mappings stay mapped); a completion's drop does nothing, so the parent's fixed files stay registered |
| `LibcPoller` | the epoll instance is shared | every call answers `Forked`; its drop closes the child's copy of the descriptor and tells no kernel |
| `LibcChild` | its pidfd names the parent's process | `wait` and the other calls answer `Forked`; its drop neither kills nor reaps |
| `LibcSubscription`, and the signal table | the eventfds are shared, and the handler stays installed | the subscription answers `Forked`; its drop leaves the slot (the parent's); the handler ignores the inherited slots until the child first uses `Signals`, which clears them without closing the inherited numbers |
| `LibcJoinHandle` | the thread is not in the child | `join` and `join_by` answer `Forked`; its drop makes no leak report and tells no kernel |
| `LibcFd` and the handles built on it, `LibcMapping`, `PosixRegion` | the world's kernel may hold a lock another thread took before the fork, and counts the parent's handles | their calls work on the child's copy; the drop of one the parent made closes or unmaps the child's copy straight through the system and tells no kernel; one the child makes tells its kernel as usual |
| `LibcNet::resolve_by` | glibc's resolver lock has no fork handler, and may be held by a lookup thread that is not in the child | in a child of a process that has started a lookup, it answers `Forked` at once rather than wait for ever ([05](05-net.md), section 3e) |
| `DlLoader`'s link-map calls (not guarded) | they take glibc's loader lock, which a fork does not reset | a child of a threaded parent must not call them; binding symbols through its own records is safe ([10](10-other-parts.md), section 3f) |

One rule covers every drop: a handle remembers the process that made it, and its drop in any
other process tells no kernel (no `enter`, no `leave`, no `leak`). Each handle carries the
4-byte guard for it, and its drop reads the guard's word once.

`Forked` arrives as an `io::Error` whose payload is the [`Forked`](https://docs.rs/worldports/0.3.0/worldports/struct.Forked.html) value, so a caller tells it
from any other error with `e.get_ref().is_some_and(|e| e.is::<Forked>())`.

### 3c. The cells' generation

The cells (chapter [14](14-cells.md)) do not refuse in a child; they recover. A cell another
thread was initialising at the fork carries a mark from the parent's **fork generation**, which
reads as stale in the child, so the child's first look runs `init` itself. A cell the *forking*
thread was initialising is re-marked as its own by a `pthread_atfork` child handler that
worldports registers before `main`. A child made by `_Fork` or a raw `clone` runs no handler, and
calls [`enter_forked_child`](https://docs.rs/worldports/0.3.0/worldports/fn.enter_forked_child.html) first, on its only thread, before any world call; the third usage
example does exactly that. A value finished before the fork is kept.

### 3d. The world's locks: a timeout, not a hang

The world's mutex, condvar and barrier carry **no** guard: they are plain words in memory. A
mutex that another thread held at the fork is still marked held in the child, and nobody will
release it. What changes is the ending. Because every wait has a deadline (chapter
[13](13-threads.md)), the child's `lock_by` answers `None` at its deadline instead of hanging,
and the child's code can report and `_exit`. That is a diagnosis, not a cure: a child should not
take a lock another thread might hold.

### 3e. Workers, and simulated worlds

A **worker** started with `fork_worker_by` (chapter [07](07-processes-signals.md)) is forked
from a small fork server started before `main`, while the program had one thread. It inherits
none of the program's threads, locks, rings or subscriptions, so none of the above applies to
it. That is the recommended way to run code in a child.

A world whose `Threads` is a simulator's scheduler **refuses** fork: its children and workers
are scripted, and a raw `fork` ends the run. The conformance cases that fork
([`threads_fork_guarded`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.threads_fork_guarded.html), [`ring_forked`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.ring_forked.html), [`child_after_fork`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.child_after_fork.html), [`subscription_after_fork`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.subscription_after_fork.html),
[`threads_cached_fork`](https://docs.rs/worldports/0.3.0/worldports/conformance/fn.threads_cached_fork.html)) take a [`Forker`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Forker.html) from the caller, which runs a check in a forked copy
and reports how it ended ([`ChildEnd`](https://docs.rs/worldports/0.3.0/worldports/conformance/enum.ChildEnd.html)); chapter [17](17-conformance.md) shows one.

### 3f. What the program must still do

The guards stop worldports' own handles from harming the parent. They cannot make the child's
*own* code safe:

| Rule | Why |
|---|---|
| Prefer `spawn` (a new program) or a worker to a raw `fork` | neither inherits the parent's threads, locks or rings |
| In a raw `fork` child, call only async-signal-safe functions until `exec` or `_exit` | another thread may have held a C library lock (`malloc`'s, stdio's) at the fork; glibc protects its own allocator, but not every library protects its locks |
| Leave the child with `_exit`, never `exit` or a return from `main` | `exit` flushes stdio buffers copied from the parent (output printed twice) and runs the parent's `atexit` handlers and destructors |
| Never take a lock another thread might hold | it may be held forever in the child; the world's lock at least times out |
| Close or mark close-on-exec what the child must not keep | plain sockets, pipes and files are shared as Unix shares them: no guard |
| Give your own long-lived handles a guard (`ForkGuardOf<W>`, `ChildSafe`) | the same reason worldports' handles have one |
| After `_Fork` or a raw `clone` without `CLONE_VM`, call `enter_forked_child` first if the child uses a world's cells | no fork handler ran |
| In a `vfork` or `CLONE_VM` child, only `exec` or `_exit` | it shares the parent's memory; no guard can see it |

-----

## 4. Usage

Each example forks the running process. The child checks what it sees and leaves with `_exit`;
the parent reads its exit status. The examples call `fork`, `waitpid` and `_exit` through the
[`libc`](https://crates.io/crates/libc) crate directly, so a program copying them needs `libc` as a
dependency beside `worldports` and `worldports-host`.

**A value of your own behind the world's guard.** A `ChildSafe` holding an order book refuses
access in the child; the guard and the wrapper agree.

```rust
use worldports::{ChildSafe, Forked, prelude::*};
use worldports_host::Host;

/// Waits for child `pid`, and answers whether it exited 0.
fn passed(pid: libc::pid_t) -> bool {
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    let reaped = unsafe { libc::waitpid(pid, &raw mut status, 0) };
    reaped == pid && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
}

let guard = Host.os().fork_guard();
let book = ChildSafe::new(guard, vec![5912.25_f64, 5912.50]);
assert!(!guard.is_forked());

// SAFETY: the child only reads the guards, which reads memory, then leaves by `_exit`.
let pid = unsafe { libc::fork() };
assert!(pid >= 0, "fork");
if pid == 0 {
    let refused = guard.is_forked() && guard.check() == Err(Forked) && book.get().is_err();
    // SAFETY: ends the child at once, running none of the parent's destructors.
    unsafe { libc::_exit(if refused { 0 } else { 1 }) };
}
assert!(passed(pid), "the child saw the fork");
assert_eq!(book.get().map(Vec::len), Ok(2), "the parent's value is untouched");
```

Notice that the child never forked "on purpose" from the guard's point of view: the guard read
the wiped page, with no handler involved.

**The parent's poller and thread handle, in the child.** Both answer `Forked`; dropping the
poller in the child leaves the parent's untouched, and both still work in the parent.

```rust
use std::{io, time::Duration};

use worldports::{Event, Forked, prelude::*};
use worldports_host::Host;

/// Waits for child `pid`, and answers whether it exited 0.
fn passed(pid: libc::pid_t) -> bool {
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    let reaped = unsafe { libc::waitpid(pid, &raw mut status, 0) };
    reaped == pid && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
}

/// Whether `e` is the `Forked` refusal.
fn forked(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<Forked>())
}

let (os, threads) = (Host.os(), Host.threads());
let deadline = Host.clock().now() + Duration::from_secs(5);
let poller = os.poller_create()?;
let t = threads.clone();
let mut feed = threads.spawn("spx-feed", move || {
    t.park_by(deadline);
})?;

// SAFETY: the child makes only guarded calls, which refuse before any system call, then `_exit`.
let pid = unsafe { libc::fork() };
assert!(pid >= 0, "fork");
if pid == 0 {
    let polled = Host.os().poller_wait(&poller, &mut [Event::EMPTY; 1]).map(|e| e.map(<[Event]>::len));
    let joined = Host.threads().join(&mut feed).map(|j| j.map(drop));
    let refused = polled.as_ref().is_err_and(forked) && joined.as_ref().is_err_and(forked);
    drop(poller); // leaves the descriptor open: the epoll instance is the parent's too
    // SAFETY: ends the child at once.
    unsafe { libc::_exit(if refused { 0 } else { 1 }) };
}
assert!(passed(pid), "the child was refused both");

assert_eq!(os.poller_wait(&poller, &mut [Event::EMPTY; 1])?.map(<[Event]>::len), None, "nothing ready yet");
threads.unpark(&threads.thread_of(&feed));
assert!(threads.join_by(&mut feed, deadline)?.is_some(), "joined in the parent");
# Ok::<(), io::Error>(())
```

Notice that the refusals cost the child nothing: each guarded call checks its guard first, so
the child never touched the parent's epoll instance or waited for a thread it does not have.

**A cell in another thread's `init`, across `_Fork`.** glibc's `_Fork` runs no fork handler, so
the child calls `enter_forked_child` first. The child then runs its own `init`; the parent's
still runs exactly once.

```rust
use std::{
    ffi::c_int,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc,
    },
    thread,
};

use worldports::{WorldCell, enter_forked_child, prelude::*};
use worldports_host::Host;

unsafe extern "C" {
    /// glibc's `_Fork`: a fork that runs no `pthread_atfork` handler.
    fn _Fork() -> c_int;
}

/// Waits for child `pid`, and answers whether it exited 0.
fn passed(pid: libc::pid_t) -> bool {
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    let reaped = unsafe { libc::waitpid(pid, &raw mut status, 0) };
    reaped == pid && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
}

static STRIKES: WorldCell<u32> = WorldCell::new();
static INITS: AtomicUsize = AtomicUsize::new(0);

let (started, in_init) = mpsc::channel();
let (release, released) = mpsc::channel::<()>();
let builder = thread::spawn(move || {
    Host.cached(&STRIKES, || {
        INITS.fetch_add(1, SeqCst);
        started.send(()).expect("the parent waits");
        released.recv().expect("the parent releases");
        41 // SPX strikes from 5800 to 6800, every 25 points
    })
    .copied()
});
in_init.recv().expect("init started");

// SAFETY: the child makes one enter, one cell look and `_exit`.
let pid = unsafe { _Fork() };
assert!(pid >= 0, "_Fork");
if pid == 0 {
    // SAFETY: a `_Fork` child, with its own copy of memory, on its only thread, before any
    // world call.
    unsafe { enter_forked_child() };
    let mine = Host.cached(&STRIKES, || 7).copied(); // the builder is not here: claim it
    // SAFETY: ends the child at once.
    unsafe { libc::_exit(if mine == Some(7) { 0 } else { 1 }) };
}
assert!(passed(pid), "the child ran its own init");

assert_eq!(Host.cached(&STRIKES, || 9), None, "the parent's init is still running");
release.send(()).expect("init waits");
assert_eq!(builder.join().expect("no panic"), Some(41));
assert_eq!(INITS.load(SeqCst), 1, "the parent ran its init once");
```

Notice the two sides of one cell: in the child the parent's half-made value is abandoned and
made afresh, and in the parent nothing changed, because the child's writes went to its own copy
of memory.

-----

## 5. Guarantees and limits

**Guaranteed:**

- In a child forked from a process that made it, every call on a `Host` ring, poller, child,
  signal subscription or thread join handle answers `Forked`, and dropping one leaves the
  parent's kernel objects as they were. `resolve_by` answers `Forked` in a child of a process
  that has started a lookup.
- The guard sees every fork that copies memory, with or without fork handlers: `fork`, `_Fork`,
  `clone` without `CLONE_VM`.
- The signal handler writes nothing for the inherited subscriptions until the child first uses
  `Signals`, which clears them.
- The cells recover in a child: a stale claim is claimed afresh, the forking thread's claims stay
  its own (after `fork`, or after `_Fork` with `enter_forked_child`), and finished values stay.
- A world lock held at the fork ends in a timeout in the child, not a hang.
- A worker never inherits the program's threads, locks or handles.

**Not guaranteed:**

- **A memory-sharing child is not detected.** A `vfork` or `CLONE_VM` child shares the parent's
  memory, so its guard reads "not forked"; it must only `exec` or `_exit`.
- **Plain descriptors are not guarded.** A socket, pipe, eventfd or file is shared as Unix shares
  it; what the child does through it, the parent sees.
- **Locks are not repaired.** No world lock, std lock or C library lock is released for the
  child.
- **The loader's link map is not guarded.** `DlLoader`'s calls that walk the link map take
  glibc's lock; a child of a threaded parent must not call them.
- **Your own types are yours to guard.** Only the handles above, and what you wrap in a
  `ChildSafe`, know they were copied.
- **A simulated world with a scheduler has no fork.** It refuses, and scripts its children.

-----

## 6. Checklist

- Start child programs with `spawn` and child code with a worker; reach for a raw `fork` only
  when neither fits.
- In a raw `fork` child: async-signal-safe calls only, then `exec` or `_exit`; never `exit`.
- Expect `Forked` from any guarded handle the parent made, and build new ones in the child if it
  needs them.
- Never take a lock in the child that another thread might have held at the fork.
- Wrap long-lived values of your own that name per-process resources in `ChildSafe`, or keep a
  `ForkGuardOf<W>` beside them and check it in `Drop`.
- After `_Fork` or a raw `clone` without `CLONE_VM`, call `enter_forked_child` on the child's only
  thread before any world call, if the child uses cells.
- Run the fork conformance cases on any world you write, with a `Forker` that really forks.

-----

## 7. Further reading

- docs.rs: [`ForkGuard`](https://docs.rs/worldports/0.3.0/worldports/trait.ForkGuard.html),
  [`Forked`](https://docs.rs/worldports/0.3.0/worldports/struct.Forked.html),
  [`ChildSafe<T, G>`](https://docs.rs/worldports/0.3.0/worldports/struct.ChildSafe.html),
  [`ForkGuardOf<W>`](https://docs.rs/worldports/0.3.0/worldports/type.ForkGuardOf.html),
  [`Os::fork_guard`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#tymethod.fork_guard),
  [`HostForkGuard`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.HostForkGuard.html),
  [`enter_forked_child`](https://docs.rs/worldports/0.3.0/worldports/fn.enter_forked_child.html),
  [`Forker`](https://docs.rs/worldports/0.3.0/worldports/conformance/trait.Forker.html).
- In this guide: [13 Threads](13-threads.md); [14 Cells](14-cells.md) for the fork generation;
  [06 The ring](06-ring.md); [07 Processes and signals](07-processes-signals.md) for workers
  and the signal table; [17 Conformance](17-conformance.md).
- Linux and POSIX: [`fork(2)`](https://man7.org/linux/man-pages/man2/fork.2.html),
  [`madvise(2)`](https://man7.org/linux/man-pages/man2/madvise.2.html) (`MADV_WIPEONFORK`),
  [`pthread_atfork(3)`](https://man7.org/linux/man-pages/man3/pthread_atfork.3.html),
  [`signal-safety(7)`](https://man7.org/linux/man-pages/man7/signal-safety.7.html) for the
  async-signal-safe functions, and [`vfork(2)`](https://man7.org/linux/man-pages/man2/vfork.2.html).
- Andrew Baumann et al., [*A fork() in the road*](https://www.microsoft.com/en-us/research/publication/a-fork-in-the-road/)
  (HotOS 2019), on why fork and threads mix badly.
