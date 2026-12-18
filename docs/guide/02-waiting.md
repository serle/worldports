# The waiting rule: no call blocks, and every wait has a deadline

This chapter teaches the one convention every part of worldports follows when an answer depends
on someone else: a plain call never blocks and answers "nothing yet" as `Ok(None)`, and its
`_by(deadline)` form waits, but never past a deadline read on the world's clock. It explains how
`Host` keeps that promise on real descriptors (per-call no-wait flags rather than the
descriptor's own flag), why it refuses to make a listener or an eventfd blocking, and the
failures that motivate those choices, and then how one wait covers many descriptors at once: `poll`
and the epoll poller. Chapter [01](01-worlds.md) introduced worlds and parts; chapter
[03](03-time.md) covers the clock the deadlines are read on.

-----

## 1. The problem: a call that waits for ever, or never stops trying

Some calls depend on another party. A `recv` on a socket has an answer only once a peer sends; an
`accept` only once a client connects; a read of a child's pipe only once the child writes. Call
such a call a **wait**: a call whose answer depends on something another party does. Reading a
file is not a wait (the data is on the disk); receiving a message is. A file read can still take
time, because the disk is slow (section 2 says what the rule promises for it).

A **blocking** call is one that, when there is nothing yet, puts the calling thread to sleep
inside the kernel until there is. A **non-blocking** call answers at once instead, with "try
again later" (Linux's `EAGAIN`, `std`'s `ErrorKind::WouldBlock`). Linux decides which one a call
is in two ways:

- the **descriptor's flag**, `O_NONBLOCK`, set with `fcntl(2)`, which makes every later call on
  that descriptor non-blocking;
- a **per-call flag**, passed to one call only: `MSG_DONTWAIT` to `send`/`recv`, `RWF_NOWAIT` to
  `preadv2`/`pwritev2`.

Waiting goes wrong in two opposite ways.

**A hang past the deadline.** A natural way to write a wait with a deadline is: "look with the
plain call; if nothing, wait for the descriptor to be ready or the deadline; at the deadline, take
one last look". Now suppose the program has cleared `O_NONBLOCK` on a listener (the descriptor's
flag above). The last look is then a *blocking* `accept`: with no client coming, the
call that promised to return at its deadline never returns, and only an outside time limit ends
the run. A plain read of an eventfd (a kernel counter, defined in section 3d) made blocking hangs
the same way, asleep until someone writes to it.

**A busy spin.** Suppose a wait for room to send asks the kernel for "writable" and, by mistake,
also for "the peer has closed its writing side" (`EPOLLRDHUP`). That second condition is
**level-triggered**: once true, it is reported on every wait until the socket closes. A server
streaming a large response to a client that has sent its request and then shut down its writing
side is woken at once on every wait, finds no room, and waits again: a core at 100% doing
nothing. The effect is easy to reproduce with raw `epoll` on a Unix stream pair whose send buffer
is full and whose peer has shut its writing side. The method: fill the buffer with non-blocking
sends, `shutdown(SHUT_WR)` the peer, register the sender with `epoll_ctl` for the interest shown,
then call `epoll_wait` with a zero timeout in a loop for 100 ms and count the calls that report
the socket. Run as a small program (not in the repository) pinned to one idle core of an AMD
Ryzen Threadripper PRO 9975WX under Linux 7.0, two runs gave:

```text
asked EPOLLOUT: 0 wakes in 100 ms
asked EPOLLOUT | EPOLLRDHUP: 486476 wakes in 100 ms      (second run: 486464)
```

Both are bugs of the same rule, stated loosely. The rule below states it exactly.

-----

## 2. The idea: one convention for waiting

**The waiting rule** binds every part.

1. **The plain verb never waits.** `recv`, `send`, `tcp_accept`, `eventfd_read`, `poll`,
   `Threads::lock`, `Processes::wait` answer at once. The rule has no exceptions. A call that can
   only wait (`sleep_by`, `futex_wait_by`) simply has no plain form. The rule is about waits, calls that depend on another
   party. **Disk I/O and the durability calls are not waits**: a plain file read (`read_at`) and a
   sync (`sync_all`, `sync_data`) may block for as long as the device takes, seconds on a failing
   disk. Where that matters, use `read_at_with(.., RwFlags::NOWAIT)` (chapter [04](04-files.md)),
   or the ring (chapter [06](06-ring.md)), or call them on a thread of their own.
2. **"Nothing yet" is `Ok(None)`**, or `None` from a call that cannot fail. Never `WouldBlock`,
   never `Ok(0)`. A full buffer is "nothing yet" as much as an empty one (`send` with no room,
   `eventfd_write` at the counter's maximum). `Ok(Some(0))` from a stream `recv` into a non-empty
   buffer means the peer closed the connection in order, and only that.
3. **`x_by(.., deadline)` answers exactly what `x` answers**, after waiting until `x` would not
   answer "nothing yet", or until the deadline. At the deadline it takes one last look, and
   answers "nothing yet" only if that look finds nothing.
4. **`TimedOut` is never an error** of a world call. A deadline passing is an answer, not a
   failure. `TimedOut` appears only where a peer or the kernel reports one (an unanswered TCP
   handshake).
5. **A deadline is a [`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html)**
   on the world's clock: never an `Option`, never a `Duration`, and the last argument before any
   closure.
6. **That clock is monotonic.** It never goes backwards, and it moves only by its own source:
   real time on `Host`, the test's `advance` on a manual clock (chapter [03](03-time.md)). It is
   never set to a new value by an outside party, as the calendar clock is. Every wait compares its
   deadline with `w.clock().now()` and nothing else, so a deadline computed once means the same
   instant to every call it is passed to.

A plain call is a question; a `_by` call is the same question asked until it has an answer or
time runs out.

```text
   plain call  x(..)                          x_by(.., deadline)

   is there an answer now?                    loop:
     yes --> Ok(Some(answer))                   look = x(..)          (never blocks)
     no  --> Ok(None)   "nothing yet"           Some(v)?  ----------> Ok(Some(v))
   an error --> Err(e)                          now() >= deadline? -+
                                                wait until ready    |
                                                  or deadline       |
                                                  (poll, futex, ..) |
                                                  ready  -> loop    |
                                                  deadline ---------+
                                                                    v
                                                the last look = x(..)  (never blocks)
                                                  Some(v) ----------> Ok(Some(v))
                                                  None    ----------> Ok(None)
```

Every `_by` form takes the last look: `Host`'s waits on its own descriptors, the `_by` forms of
`Net` that the contract provides for every network part, the `Threads` waits and `cached_by`. A
call that is only a wait looks at what it waits for: `tcp_connect_by` makes a zero-wait `poll`
for writable, `Host`'s `resolve_by` reads the lookup's status (it answers `Ok(None)` at once for
a deadline already passed when it is called), `park_by` reads its permit and `barrier_wait_by`
its generation. For a condition variable the look is the one a notify needs: `condvar_wait_by`
answers `None` at its deadline even if a notify landed then; the notify is passed on to another
waiter, never lost, and the caller rechecks its condition as with any condvar. Two features of
the loop carry the lessons of section 1.

- **The look is the plain call**, so the loop inherits clause 1: if the plain call can never
  block, no pass of the loop can hang. The hang of section 1 was a look that could.
- **The clock is read on every pass**, not only when the wait times out. A descriptor can be
  "ready" while the look still finds nothing: a socket with a pending error stays readable, and a
  wake can be taken by another reader first. Without the clock check, such a loop spins through
  ready-but-empty passes past its deadline for ever.

Some calls are only waits, and have only the `_by` form; the others come in pairs.

| Pairs: `x` and `x_by` | Only a wait: `x_by` alone | Its non-waiting partner |
|---|---|---|
| `recv`, `send`, `recv_msg`, `send_msg`, … | `tcp_connect_by` | `tcp_connect_start` starts the connection |
| `tcp_accept`, `unix_stream_accept` | `ring_enter_by` | `ring_submit` submits and never waits |
| `eventfd_read`, `eventfd_write` | `futex_wait_by`, `futex_wait_bitset_by`, `spin_wait_by` | none: they only wait |
| `poll`, `poller_wait` | `resolve_by`, `fork_worker_by` | none |
| `Processes::read`, `write`, `wait` | `Clock::sleep_by` | none |
| `Threads::join`, `lock` | `park_by`, `condvar_wait_by`, `barrier_wait_by` | none |

-----

## 3. How worldports does it

### 3a. "Nothing yet" in the signatures

Every call that can have nothing yet returns `io::Result<Option<T>>`:
[`Net::recv`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.recv) is
`io::Result<Option<usize>>`, `Os::eventfd_read` is `io::Result<Option<NonZeroU64>>`. A call that
cannot fail returns `Option<T>`: [`Os::futex_wait_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#tymethod.futex_wait_by)
answers `Option<WaitEnd>`, `None` at the deadline. The type makes "nothing yet" impossible to
mistake for an error, and impossible to ignore.

**Waiting on some bits of a word.** A futex wait can also name *which* wakes it answers to: a
**mask**, 32 bits, given to the wait and to the wake. A wake reaches only the waiters whose mask
shares a bit with its own, so one word can carry several conditions, such as a lock whose readers
and writers sleep on the same word and are woken a kind at a time.

```text
   waiters on one word              futex_wake_bitset(word, n, WRITER)
   ───────────────────              ─────────────────────────────────────────
   reader   mask 0b01   ──────────  not woken: no bit in common
   writer   mask 0b10   ──────────  woken
   futex_wait_by        ──────────  woken: a plain wait holds all 32 bits
   (and a plain futex_wake wakes all three, whatever their masks)
```

[`Os::futex_wait_bitset_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.futex_wait_bitset_by)
and `Os::futex_wake_bitset` take the mask as a `NonZeroU32` (the kernel refuses an empty one,
and the type rules it out). Unlike the plain pair they answer `io::Result`: a world that does not
serve masks refuses with `Unsupported`, and the existing waits keep their signatures. A world that
serves them answers no error, and the wait follows the world's clock as `futex_wait_by` does:
`Ok(None)` once that clock passes the deadline.

```rust
use std::{num::NonZeroU32, sync::atomic::AtomicU32, time::Duration};

use worldports::{Clock, WaitEnd, prelude::*};
use worldports_host::Host;

let (reader, writer) = (NonZeroU32::MIN, NonZeroU32::MIN.saturating_add(1));
let word = AtomicU32::new(0);
let os = Host.os();
// Nobody waits: a wake of any mask wakes nobody, and the count says so.
assert_eq!(os.futex_wake_bitset(&word, 1, writer)?, 0);
// The word already differs: the wait answers at once.
assert_eq!(os.futex_wait_bitset_by(&word, 1, reader, Host.clock().now() + Duration::from_secs(1))?, Some(WaitEnd::Changed));
# Ok::<(), std::io::Error>(())
```

*What goes wrong without it:* `std`'s non-blocking sockets report "nothing yet" as
`Err(WouldBlock)`, so every caller must remember to match that one error kind out of the error
path. A caller that forgets treats an empty socket as a broken one and tears the connection down.

### 3b. The `_by` forms, and the clock read on every pass

The contract provides the `_by` forms of `Net` for every implementor, built from the plain call
and [`Net::poll_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.poll_by),
and reads [`Net::now`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#tymethod.now), the
clock the part reads its deadlines on, on every pass of the loop drawn above. `Host`'s own waits
follow the same shape:

- **A wait in the kernel** (`poll`, `futex`) is given the time left: the deadline minus the
  world's `now`, converted to a kernel timeout. When a `_by` loop's wait ends with nothing to take
  (another reader won the wake), the loop looks again and recomputes the time left from the
  clock.
- **A spin** (`spin_wait_by`, a busy wait on a word with no sleep) reads the clock once every
  1024 turns, because a clock read costs more than a turn; once the deadline has passed it takes
  one last look and answers.
- **The last look is the plain call.** `Host`'s waits on its own descriptors (an eventfd, a pipe,
  a child, a signal subscription) look once more at the deadline, so an answer that arrived as
  time ran out is not lost. That look is safe only because the plain call never blocks, which
  section 3c makes true on real descriptors. The `_by` forms of `Net` that the contract provides,
  which `Host`'s `Net` uses as they are, do the same: when `poll_by` reaches the deadline with
  nothing ready, they make one last plain call and answer what it finds (chapter [05](05-net.md)
  draws that loop). `tcp_connect_by` has no plain call, so its last look is a zero-wait `poll`
  for writable: a handshake that completed as the wait ended answers the stream. *What goes
  wrong without it:* a datagram that lands in the instant between the wait's timeout and its
  return is left in the socket, and the caller is told "nothing yet" about a message that had
  arrived before its deadline.
- **A futex wait looks again too.** The `Threads` waits on `Host` (`join_by`, `park_by`,
  `lock_by`, `barrier_wait_by`) and `cached_by` sleep on a futex word, and a wake can lose the
  race to the timeout: the thread ended, the lock was freed or the cell's value was published,
  but the kernel reports the timeout. Each reads its word once more after a wait that timed out,
  and answers what it finds. A condvar notify is a hint, not a value, so for `condvar_wait_by`
  the rule means this: it answers `None` at its deadline even if a notify landed then; the notify
  is passed on to another waiter, never lost, and the caller rechecks its condition as with any
  condvar (std's `wait_timeout` and `pthread_cond_timedwait` make the same promise).

### 3c. Why per-call flags, and not the descriptor's flag

To keep a plain call from blocking, `Host` could set `O_NONBLOCK` on every descriptor and rely on
it. It does not, because of where that flag lives.

A **file descriptor** is a small integer in one process's table. It points at an **open file
description**, the kernel's record of one opened file or socket, which holds the offset and the
status flags. Several descriptors can point at one description: a `dup`, a descriptor inherited
by a child, or one passed over a Unix socket.

```text
   process A's descriptor table                    the kernel
     fd 3  ---------------------------+
     fd 7  (dup of fd 3) -------------+---->  open file description
                                      |       +---------------------------+
   process B's descriptor table       |       | status flags: O_NONBLOCK  |  <- one flag,
     fd 4  (passed over a socket) ----+       | offset, the socket ...    |     every holder
                                              +---------------------------+

   recv(fd 3, buf, MSG_DONTWAIT)    the flag rides on this one call: no holder can change it
```

`O_NONBLOCK` is a property of the description, so any holder can change it for all of them: a C
library the program handed a duplicate to, a child process, or the program itself through
`fcntl_setfl`. A per-call flag cannot be changed by anyone else. So `Host` passes one on every call
that has one:

| Calls | Per-call flag | What it does |
|---|---|---|
| `send`, `recv`, `send_msg`, `recv_msg`, the batches, the error queue | `MSG_DONTWAIT` | the socket call answers `EAGAIN` instead of sleeping |
| every send | `MSG_NOSIGNAL` | a closed peer is `BrokenPipe`, not a `SIGPIPE` that ends the process |
| pipe reads and writes, `eventfd_read`, a subscription's read | `RWF_NOWAIT` (to `preadv2`/`pwritev2`) | the read or write answers `EAGAIN` instead of sleeping |
| `Fs::read_at_with(.., RwFlags::NOWAIT)` | `RWF_NOWAIT` | a read of data not yet in the page cache answers `Ok(None)` |

This is how a **blocking** socket that a vendor library handed over, borrowed as a `LibraryFd`
(chapter [08](08-heterogeneous.md)), still never stalls a plain call.

### 3d. The two refusals: listeners and eventfds stay non-blocking

Two calls have no per-call flag. `accept4(2)`, which takes a connection off a listener, has none;
and an eventfd (a kernel counter used to wake another thread, read and written with 8-byte
values) refuses `RWF_NOWAIT` on a write. For these, the descriptor's own flag is the only
protection, so `Host` keeps it set:

- the world makes every listener and every eventfd with `O_NONBLOCK`, and marks its own handle;
- [`Os::fcntl_setfl`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.fcntl_setfl)
  refuses to clear `NonBlock` on such a description, with `InvalidInput`, before any system call;
- a handle the world did not mark (a duplicate, a borrowed view, one received over a socket) is
  asked what it names: a socket whether it listens now (`SO_ACCEPTCONN`), any other descriptor
  whether it is an eventfd (`/proc/self/fdinfo`);
- a descriptor adopted from outside is set `O_NONBLOCK` at adoption. Adopting means turning a
  `std` `OwnedFd` into `Host`'s own handle for a descriptor of any kind,
  [`LibcFd`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcFd.html), with
  `os.adopt_fd(owned)` (chapter [11](11-calls.md), section 3i).

*What goes wrong without it:* exactly the hang of section 1. Clearing the flag on a listener turns
the plain `tcp_accept` into a call that sleeps until a client comes, and turns any look a
`tcp_accept_by` makes after a wake that another thread's `accept` won into the same sleep, past
its deadline.

### 3e. The deadline is a `Timestamp`, and the wall clock is not consulted

Every deadline is a `Timestamp` read from `w.clock().now()`. On `Host` that clock is
`CLOCK_MONOTONIC` from the process's first read: it is monotonic, and no outside party can step
it. The calendar time (`WallTime`)
is a different type that no wait accepts. *What goes wrong without it:* a deadline computed from
the wall clock turns a 3-second timeout into an hour and 3 seconds when an operator or NTP (the
network time protocol daemon) steps the clock back an hour. Chapter [03](03-time.md) tells the full story.

Under a test clock, the deadline is the test's: `parts! { clock: ManualClock::at(..) }` builds
`Host`'s system-call parts reading that clock. The rule is the same on every clock:

> **A wait answers "nothing yet" only once the world's own clock has passed the deadline.**

The kernel knows nothing of a manual clock, so a wait on a real descriptor is made in steps:

```text
   recv_by(&socket, &mut buf, deadline)
        │
        ▼
   look ── bytes? ──────────────────────────────► Ok(Some(n))
        │ none
        ▼
   left = deadline − w.clock().now()      (read on the WORLD'S clock)
        │
        ▼
   ask the kernel to wait for the socket, at most `left` of REAL time
        │
        ├── the socket is ready ──► look again
        │
        └── the kernel's timeout ended ──► has the world's clock passed the deadline?
                                             │ yes ──► one last look, then Ok(None)
                                             └ no  ──► read the time left again, wait again
```

On `Host` the two clocks are the same one, so the first timeout is the deadline. On a manual
clock that nothing moves, the wait never answers "nothing yet": it is held until what it waits
for arrives, or until a test moves the clock past the deadline. An advance does not wake the
wait by itself; the wait sees it when its current step ends, which is at most the time that was
left on the clock when the step began. A deadline already passed on the manual clock answers at
once.

### 3f. Vendor libraries' blocking calls

A vendor's C library may offer only a blocking entry with no timeout (wait for a device
completion, say). Such an entry is never called on a caller's wait path. Either make its
descriptor non-blocking and wait on it with a deadline through the world (`poll_by`, the poller),
or call the entry on a thread from `w.threads().spawn` and wait for that thread with
`join_by(deadline)` (chapter [13](13-threads.md)).

-----

### 3g. A condition only a call can read: `spin_poll_by`

Some conditions are not a word in memory: a device library's "is the transfer done" entry, a
completion queue with no descriptor. The loop over one is short, and three device crates would
each write it slightly differently, so the world has it once:

```rust
use worldports::{Timestamp, World};

fn completed<W: World>(w: &W, deadline: Timestamp, is_done: impl Fn() -> bool) -> Option<()> {
    w.spin_poll_by(deadline, || is_done().then_some(()))
}
```

`w.spin_poll_by(deadline, poll)` calls `poll` until it answers `Some` and returns that, or
`None` once the deadline passes on the world's clock, after one last poll. It is a method of
the world, not of a part, because it needs two parts: the clock for the deadline, and the
threads for the two hints it gives between polls (`idle_hint`, then `spin_hint`). It is not a
call of its own. A simulated world sees the clock read and the two hints of each empty pass,
and the hints are where it runs another thread or moves time on. `poll` is yours, and is a
world call when you make it one (`w.call::<..>()`, chapter 11). For a condition that *is* a
word in memory, use `spin_wait_by` or `spin_until_by`: a simulated world wakes those exactly
when the word changes.

## 4. Waiting on many things at once: readiness, `poll` and the poller

A `_by` call waits on one thing. A real program waits on several: a quote handler waits for the
next quote on its feed socket, for a helper process to end, and for the operator's request to stop,
and must wake for whichever comes first. Waiting on each in turn, one `recv_by` after another,
sleeps on the first while the second is already ready. What is needed is one wait over many
descriptors, which tells the program *which* are ready; the program then makes the plain calls on
those.

### 4a. Readiness and interest

**Readiness** is the kernel's answer to "would a call on this descriptor do something now?". A
socket is *readable* when a `recv` would find data (or the peer's close), *writable* when a `send`
would find room. An **interest** is what a wait asks about. worldports has one type for each, both
small sets of flags combined with `|`:

| Type | Flags | Used as |
|---|---|---|
| [`Interest`](https://docs.rs/worldports/0.3.0/worldports/struct.Interest.html) | `READABLE`, `WRITABLE`, `PRIORITY` (urgent data or a state change); the poller's modifiers `EDGE` and `ONESHOT` | what a wait asks for |
| [`Readiness`](https://docs.rs/worldports/0.3.0/worldports/struct.Readiness.html) | `READABLE`, `WRITABLE`, `PRIORITY`, `ERROR` (an error is pending), `HANGUP` (both directions closed), `READ_CLOSED` (the peer closed its writing side) | what was found ready |

`ERROR` and `HANGUP` are reported whatever the interest: a wait for "readable" on a socket that
failed wakes, so the program's next plain call can collect the error.

What is readable depends on the descriptor: a socket with data, a listener with a connection
waiting, a pipe with bytes, an eventfd above zero, a child's handle once the child has ended
(chapter [07](07-processes-signals.md)), a signal subscription once its signal arrived. All of them
are descriptors of the `Os` part, so one wait can hold any mix of them. A regular file is always
"ready" in the kernel's eyes and cannot be put in a poller (`EPERM`): file reads are not waits.

### 4b. Two tools: `poll` for a list, the poller for a loop

```text
   poll: the list travels on every call        the poller: the kernel keeps the list

   entries = [ quotes: READABLE,                poller_create()          once
               helper: READABLE ]               poller_add(quotes, READABLE, Token(1))
   poll_by(&mut entries, deadline)              poller_add(helper, READABLE, Token(2))
     each entry's .readiness is set             loop:
     answers how many are ready                   poller_wait_by(&p, &mut events, deadline)
                                                    answers the ready ones, as
                                                    (token, readiness) events

   cost per wait: every entry, every call       cost per wait: only the ready ones
   good for: a few descriptors, one wait        good for: many descriptors, a loop
```

- **`poll`.** [`Os::poll(&mut entries)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.poll)
  takes a list of [`PollEntry`](https://docs.rs/worldports/0.3.0/worldports/struct.PollEntry.html)
  values, each made with `PollEntry::new(&descriptor, interest)`. It sets each entry's public
  `readiness` field and answers how many are ready, or `Ok(None)` when none is: it never waits
  (`ppoll(2)` with a zero timeout). `poll_by(&mut entries, deadline)` waits until one is ready or
  the deadline. On `Host` it is one `ppoll(2)`. For a single socket,
  [`Net::poll(&s, interest)`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.poll)
  and `Net::poll_by` answer the socket's `Readiness` directly; they are what the `_by` forms of
  `Net` are built from.
- **The poller.** An **epoll instance** is a kernel object that keeps an *interest list*: each
  descriptor added to it, with what to watch for. [`Os::poller_create`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.poller_create)
  makes one (`epoll_create1(2)`), as the part's `Poller` type. `poller_add(&p, &fd, interest, token)`
  adds a descriptor with a [`Token`](https://docs.rs/worldports/0.3.0/worldports/struct.Token.html),
  a `u64` of the caller's choosing that comes back with every event for that descriptor;
  `poller_modify` changes the interest or token, and `poller_delete` removes the descriptor.
  `poller_wait(&p, &mut events)` fills the front of the caller's array of
  [`Event`](https://docs.rs/worldports/0.3.0/worldports/struct.Event.html)s (each a token and a
  `Readiness`) and answers that filled part, or `Ok(None)` when nothing is ready; it never waits.
  `poller_wait_by` waits until something is ready or the deadline. The array is the caller's, made
  once as `[Event::EMPTY; 64]`, so a wait allocates nothing.

*What goes wrong without them:* the program waits on one descriptor at a time, and a quote that
arrives while it sleeps on the helper waits for the helper.

### 4c. Level-triggered and edge-triggered

A poller reports a descriptor in one of two ways, chosen per descriptor with `Interest::EDGE`.

- **Level-triggered** (the default): a descriptor is reported on *every* wait while it is ready.
  Like a doorbell that keeps ringing while someone stands at the door.
- **Edge-triggered** (`EDGE`): a descriptor is reported *once per change*, when it becomes ready
  or more data arrives, and not again until the next change. Like a doorbell that rings once per
  visitor.

```text
   time ──────────────────────────────────────────────────────────────────────────►
   the socket:      data arrives            (not drained)    drained        more data
   waits:                       wait        wait                     wait           wait
   level-triggered:             ready       ready again              nothing        ready
   edge-triggered:              ready       nothing                  nothing        ready
```

Level-triggered is forgiving: a program that reads only part of what is waiting is told again on
the next wait. Edge-triggered is cheaper when many descriptors stay ready, but the program **must
drain** each reported descriptor with plain calls until `Ok(None)`, or the rest waits, unreported,
until the next arrival. `ONESHOT` reports a descriptor once and then disarms it until
`poller_modify` re-arms it, which suits handing one descriptor to one thread at a time. `poll` has
no list kept between calls, so it refuses `EDGE` and `ONESHOT` with `InvalidInput`.

The busy spin of section 1 is the level-triggered rule at work: a condition that stays true (the
peer has closed its writing side) is reported on every wait, so a loop that asks for it and does
not act on it wakes for ever. Ask only for what the next plain call will consume.

### 4d. The shape of a caller-driven loop

```text
   once:  p = poller_create();  poller_add(p, each descriptor, interest, its token)

   loop:
     ready = poller_wait_by(&p, &mut events, deadline)
       None ──────────────────► the deadline: do the timed work, set the next deadline
       Some(events) ──► for each event, match its token:
                          plain calls on that descriptor until Ok(None)   (never blocks)
                          a descriptor that is finished: poller_delete it
```

Readiness is a hint, not a promise: another thread may take the data first, so a plain call after
an event can still answer `Ok(None)`. The loop handles that for free, because it treats `Ok(None)`
as "go back to waiting". The `_by` forms of section 3b are this loop with one descriptor in it.

In a process made by `fork` from this one, the poller is the parent's epoll instance too, so every
call on it answers `Forked` (chapter [16](16-fork.md)).

-----

## 5. Usage

**Nothing yet, an answer, a deadline, and a close.** A Unix stream pair (two connected sockets in
one process) shows every answer a `recv` can give.

```rust
use std::time::Duration;

use worldports::prelude::*;
use worldports_host::Host;

let w = Host;
let (quotes, feed) = w.net().unix_stream_pair()?;
let mut buf = [0u8; 64];

assert_eq!(w.net().recv(&quotes, &mut buf)?, None); // nothing yet, at once
assert_eq!(w.net().send(&feed, b"SPX 6050.25 6050.50")?, Some(19));
assert_eq!(w.net().recv(&quotes, &mut buf)?, Some(19)); // the answer
assert_eq!(&buf[..19], b"SPX 6050.25 6050.50");

let soon = w.clock().now() + Duration::from_millis(20);
assert_eq!(w.net().recv_by(&quotes, &mut buf, soon)?, None); // the deadline: an answer, not an error

drop(feed);
assert_eq!(w.net().recv(&quotes, &mut buf)?, Some(0)); // the peer closed
# Ok::<(), std::io::Error>(())
```

Notice the three different "no data" answers: `None` (nothing yet), `None` from `recv_by` (the
deadline passed), and `Some(0)` (the peer is gone). Only the last one ends the connection.

**A caller-driven drain loop.** The plain call makes the usual loop short: take everything there
is, and stop at "nothing yet" without sleeping.

```rust
use worldports::prelude::*;
use worldports_host::Host;

/// Takes every byte waiting on `s`, and answers how many; never waits.
fn drain<W: World>(w: &W, s: &worldports::UnixStreamOf<W>) -> std::io::Result<usize> {
    let (mut total, mut buf) = (0, [0u8; 16]);
    while let Some(n) = w.net().recv(s, &mut buf)? {
        if n == 0 {
            break; // the peer closed
        }
        total += n;
    }
    Ok(total)
}

let (quotes, feed) = Host.net().unix_stream_pair()?;
for _ in 0..3 {
    Host.net().send(&feed, b"SPX 6050.25 6050.50\n")?;
}
assert_eq!(drain(&Host, &quotes)?, 60);
assert_eq!(drain(&Host, &quotes)?, 0); // nothing yet: the loop ended without waiting
# Ok::<(), std::io::Error>(())
```

Notice that `drain` never decides how long to wait: the caller does, with `recv_by` or a poller,
when it has nothing else to do.

**The eventfd stays non-blocking.** The world refuses to clear the flag that is the eventfd
write's only protection, and its plain read answers at once.

```rust
use std::io::ErrorKind;

use worldports::{EventfdFlags, StatusFlag, prelude::*};
use worldports_host::Host;

let os = Host.os();
let wake = os.eventfd(0, EventfdFlags::empty())?;
let refused = os.fcntl_setfl(&wake, StatusFlag::NonBlock, false).unwrap_err();
assert_eq!(refused.kind(), ErrorKind::InvalidInput);

assert_eq!(os.eventfd_read(&wake)?, None); // nothing yet
assert_eq!(os.eventfd_write(&wake, 3)?, Some(()));
assert_eq!(os.eventfd_read(&wake)?.map(|n| n.get()), Some(3)); // the count, taken whole
# Ok::<(), std::io::Error>(())
```

Notice that the refusal happens before any system call, so the descriptor's flags are untouched.

**A deadline on a test clock.** Under a manual clock, a deadline already passed answers at once,
and one ahead is answered only when the test has moved the clock past it. Here a second thread
moves the clock, 10 ms at a time, while the first waits on a real socket.

```rust
use std::{io, thread, time::Duration};

use worldports::prelude::*;
use worldports_host::{ManualClock, parts};

let clock = ManualClock::at("2026-12-11T14:30:00Z");
let w = parts! { clock: clock.clone() };
let (quotes, _feed) = w.net().unix_stream_pair()?;
let mut buf = [0u8; 64];

let passed = w.clock().now(); // a deadline that is already now
assert_eq!(w.net().recv_by(&quotes, &mut buf, passed)?, None);

let ahead = w.clock().now() + Duration::from_millis(30);
let answer = thread::scope(|scope| {
    // The pump: it moves the clock until the wait has answered.
    let waiter = scope.spawn(|| w.net().recv_by(&quotes, &mut buf, ahead));
    while !waiter.is_finished() {
        thread::sleep(Duration::from_millis(1));
        clock.advance(Duration::from_millis(10));
    }
    waiter.join().expect("the wait returns")
})?;
assert_eq!(answer, None);
assert!(clock.now() >= ahead, "nothing yet, and the world's clock is past the deadline");
# Ok::<(), io::Error>(())
```

Notice that the wait answered because the clock moved, not because 30 ms of real time went by:
with no pump, it would wait for the feed for ever. A test that wants every thread's waits
ordered by the clock alone, with no real waiting, needs a simulator, which models the socket
too (chapter [15](15-simulation.md)).

**One loop over a socket, a child and a signal.** The quote handler of section 4: a poller holds
the feed socket, a helper process and a subscription to `SIGUSR2` (standing in for the operator's
stop request), each with its own token, and one `poller_wait_by` wakes for whichever is ready.

```rust
use std::{io, time::Duration};

use worldports::{Command, Event, Interest, Processes, Signal, Signals, Token, prelude::*};
use worldports_host::Host;

const QUOTES: Token = Token(1);
const HELPER: Token = Token(2);
const STOP: Token = Token(3);

let w = Host;
let (os, net, processes, signals) = (w.os(), w.net(), w.processes(), w.signals());
let (quotes, feed) = net.unix_stream_pair()?;
let (helper, _) = processes.spawn(&Command { args: vec!["0.1".into()], ..Command::new("sleep") }, &[])?; // &[]: no extra descriptors passed to the child
let stop = signals.subscribe(Signal::USR2)?;

let poller = os.poller_create()?;
os.poller_add(&poller, &quotes, Interest::READABLE, QUOTES)?;
os.poller_add(&poller, &helper, Interest::READABLE, HELPER)?;
os.poller_add(&poller, &stop, Interest::READABLE, STOP)?;

net.send(&feed, b"SPX 6050.25 6050.50")?;
signals.raise(Signal::USR2)?;

let deadline = w.clock().now() + Duration::from_secs(10);
let (mut events, mut buf) = ([Event::EMPTY; 8], [0u8; 64]);
let (mut quoted, mut ended, mut stopped) = (0, false, false);
while !(quoted > 0 && ended && stopped) {
    let Some(ready) = os.poller_wait_by(&poller, &mut events, deadline)? else {
        break; // the deadline: in a real loop, the timed work goes here
    };
    for event in ready {
        match event.token() {
            QUOTES => {
                while let Some(n) = net.recv(&quotes, &mut buf)?.filter(|&n| n > 0) {
                    quoted += n; // drain until "nothing yet"
                }
            }
            HELPER => {
                ended = processes.wait(&helper)?.is_some();
                os.poller_delete(&poller, &helper)?; // an ended child stays readable: stop watching it
            }
            STOP => stopped = signals.recv(&stop)?.is_some(),
            other => unreachable!("no descriptor has token {other:?}"),
        }
    }
}
assert_eq!((quoted, ended, stopped), (19, true, true));
# Ok::<(), io::Error>(())
```

Notice that the tokens, not the descriptors, tell the loop what woke it, and that the helper is
deleted from the poller once reaped: its handle stays readable, and a level-triggered poller would
report it on every later wait.

**Level against edge, on two eventfds.** The same arrival on two descriptors, one added
level-triggered and one edge-triggered.

```rust
use worldports::{Event, EventfdFlags, Interest, Token, prelude::*};
use worldports_host::Host;

/// The tokens of the events a wait answered, in order; `None` for "nothing ready".
fn tokens(ready: Option<&[Event]>) -> Option<Vec<u64>> {
    ready.map(|events| {
        let mut t: Vec<u64> = events.iter().map(|e| e.token().0).collect();
        t.sort_unstable();
        t
    })
}

let os = Host.os();
let p = os.poller_create()?;
let (level, edge) = (os.eventfd(0, EventfdFlags::empty())?, os.eventfd(0, EventfdFlags::empty())?);
os.poller_add(&p, &level, Interest::READABLE, Token(1))?;
os.poller_add(&p, &edge, Interest::READABLE | Interest::EDGE, Token(2))?;
let mut events = [Event::EMPTY; 4];

os.eventfd_write(&level, 1)?;
os.eventfd_write(&edge, 1)?;
assert_eq!(tokens(os.poller_wait(&p, &mut events)?), Some(vec![1, 2])); // both became ready
assert_eq!(tokens(os.poller_wait(&p, &mut events)?), Some(vec![1])); // neither drained: only level

os.eventfd_read(&level)?; // drain the level one
assert_eq!(tokens(os.poller_wait(&p, &mut events)?), None); // nothing new

os.eventfd_write(&edge, 1)?; // a new arrival is a new edge
assert_eq!(tokens(os.poller_wait(&p, &mut events)?), Some(vec![2]));
# Ok::<(), std::io::Error>(())
```

Notice the second wait: the edge-triggered eventfd still holds its count, but no new change
happened, so it is not reported. A program using `EDGE` that forgot to drain would never hear of
that count again until the next write.

**A single socket's readiness.** `Net::poll` answers what one socket is ready for, at once.

```rust
use worldports::{Interest, Readiness, prelude::*};
use worldports_host::Host;

let net = Host.net();
let (quotes, feed) = net.unix_stream_pair()?;
assert_eq!(net.poll(&quotes, Interest::READABLE)?, None); // nothing to read yet
let room = net.poll(&feed, Interest::WRITABLE)?.expect("an empty buffer has room");
assert!(room.contains(Readiness::WRITABLE));

drop(feed);
let closed = net.poll(&quotes, Interest::READABLE)?.expect("the close is readable");
assert!(closed.contains(Readiness::READABLE)); // a recv would answer Some(0)
# Ok::<(), std::io::Error>(())
```

Notice that the peer's close shows as readable: the next `recv` has something to answer, the
`Some(0)` of the first example.

-----

## 6. Guarantees and limits

- **No plain call of `Host` waits** on a descriptor it made or adopted: every call passes a
  per-call no-wait flag or runs on a description the world keeps non-blocking.
- **Every `_by` form keeps its deadline,** answers `None` there, and reads the world's clock on
  every pass. "Keeps" means it returns at the deadline plus the machine's scheduling delay; the
  conformance cases allow up to 2 s of lateness on a loaded machine before they call it a breach.
- **A description shared with another process is out of reach.** That process can clear
  `O_NONBLOCK` on a listener or an eventfd, and then an `accept` or an eventfd write in this one
  can block. The world cannot see the other process's descriptor table.
- **An eventfd made outside the world and left blocking** blocks `eventfd_write` while the count
  is near its maximum; adopt it as a `LibcFd`, which sets the flag, or wait with `poll_by` first.
- **Adoption sets the flag on the description, for every holder.** Adopting a duplicate of a
  terminal's standard input leaves the shell's terminal non-blocking after the program exits.
  Adopt only a description the program alone holds.
- **The kind check needs `/proc`** for a handle the world did not mark. Without it (not mounted,
  or refused by a seccomp filter), clearing `O_NONBLOCK` on an unmarked non-socket answers the
  `/proc` open's error and changes nothing.
- **`poll` and `poller_wait` never wait**, and their `_by` forms keep their deadlines like every
  other `_by` form. A poller made in this process answers `Forked` in a child made by `fork`.
- **Readiness is a hint.** After an event, the plain call may still answer `Ok(None)`; nothing
  promises that the data is still there when the program looks.
- **Disk I/O and syncs are not waits.** A plain file read or a sync on `Host` may block for the
  device; the rule above covers calls that depend on another party.
- **A wait on a real descriptor does not watch the clock.** Under a `ManualClock`, `Host`'s waits
  sleep in the kernel for the time left on that clock, in real time, and read the clock again
  when that ends: an advance is seen then, not at once, and a clock nothing moves holds the wait
  until its event comes.

-----

## 7. Checklist

- Does every loop over a plain call stop at `Ok(None)` and hand control back to its caller?
- Does every wait in your code take a `Timestamp` deadline from `w.clock().now()`, never a
  `Duration` or an `Option`?
- Is `None` from a `_by` form handled as "the deadline passed", and never turned into an error by
  default?
- Is `Ok(Some(0))` from a stream `recv` treated as the peer's close, and nothing else?
- Do you clear `O_NONBLOCK` anywhere? On a listener or an eventfd the world will refuse; elsewhere,
  ask why.
- Does any vendor library's blocking entry run on a caller's wait path? Move it to a world thread
  joined with `join_by`.
- In a hand-written wait loop, is the clock read on every pass, not only after a timeout?
- Does a program waiting on several descriptors use one `poll_by` or one poller, not a `_by` call
  on each in turn? Does each event's handler make plain calls until `Ok(None)`?
- Is every `EDGE` descriptor drained completely after each event, and every finished descriptor
  (an ended child) deleted from a level-triggered poller?

-----

## 8. Further reading

- [`Net`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html) and
  [`Os`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html): every plain call and its
  `_by` form; [`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html);
  [`Interest`](https://docs.rs/worldports/0.3.0/worldports/struct.Interest.html),
  [`Readiness`](https://docs.rs/worldports/0.3.0/worldports/struct.Readiness.html),
  [`PollEntry`](https://docs.rs/worldports/0.3.0/worldports/struct.PollEntry.html),
  [`Token`](https://docs.rs/worldports/0.3.0/worldports/struct.Token.html) and
  [`Event`](https://docs.rs/worldports/0.3.0/worldports/struct.Event.html).
- In this guide: [03 Time](03-time.md) for the clock every deadline is read on;
  [13 Threads](13-threads.md) for `join_by`, `lock_by` and the other thread waits;
  [05 Net](05-net.md) and [07 Processes and signals](07-processes-signals.md) for the waits of
  those parts; [08 Heterogeneous hosts](08-heterogeneous.md) for `LibraryFd`.
- Linux man pages: [`open(2)`](https://man7.org/linux/man-pages/man2/open.2.html) (open file
  descriptions and `O_NONBLOCK`), [`fcntl(2)`](https://man7.org/linux/man-pages/man2/fcntl.2.html),
  [`recv(2)`](https://man7.org/linux/man-pages/man2/recv.2.html) (`MSG_DONTWAIT`),
  [`preadv2(2)`](https://man7.org/linux/man-pages/man2/preadv2.2.html) (`RWF_NOWAIT`),
  [`accept4(2)`](https://man7.org/linux/man-pages/man2/accept4.2.html),
  [`eventfd(2)`](https://man7.org/linux/man-pages/man2/eventfd.2.html),
  [`poll(2)`](https://man7.org/linux/man-pages/man2/poll.2.html),
  [`epoll(7)`](https://man7.org/linux/man-pages/man7/epoll.7.html) (level- and edge-triggered),
  [`epoll_ctl(2)`](https://man7.org/linux/man-pages/man2/epoll_ctl.2.html) and
  [`epoll_wait(2)`](https://man7.org/linux/man-pages/man2/epoll_wait.2.html).
