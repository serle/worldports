# The waiting rule: no call blocks, and every wait has a deadline

This chapter teaches the one convention every part of worldports follows when an answer depends
on someone else: a plain call never blocks and answers "nothing yet" as `Ok(None)`, and its
`_by(deadline)` form waits, but never past a deadline read on the world's clock. It explains how
`Host` keeps that promise on real descriptors (per-call no-wait flags rather than the
descriptor's own flag), why it refuses to make a listener or an eventfd blocking, and the
failures that shaped those choices. Chapter [01](01-worlds.md) introduced worlds and parts; chapter [03](03-time.md) covers the
clock the deadlines are read on.

-----

## 1. The problem: a call that waits for ever, or never stops trying

Some calls depend on another party. A `recv` on a socket has an answer only once a peer sends; an
`accept` only once a client connects; a read of a child's pipe only once the child writes. Call
such a call a **wait**: a call whose answer depends on something another party does. Reading a
file is not a wait (the data is on the disk); receiving a message is.

A **blocking** call is one that, when there is nothing yet, puts the calling thread to sleep
inside the kernel until there is. A **non-blocking** call answers at once instead, with "try
again later" (Linux's `EAGAIN`, `std`'s `ErrorKind::WouldBlock`). Linux decides which one a call
is in two ways:

- the **descriptor's flag**, `O_NONBLOCK`, set with `fcntl(2)`, which makes every later call on
  that descriptor non-blocking;
- a **per-call flag**, passed to one call only: `MSG_DONTWAIT` to `send`/`recv`, `RWF_NOWAIT` to
  `preadv2`/`pwritev2`.

Waiting goes wrong in two opposite ways, and worldports' history has a real case of each.

**A hang past the deadline.** worldports 0.3's `_by` forms were first written as "look with the
plain call; if nothing, wait for the descriptor to be ready or the deadline; at the deadline, take
one last look". On a listener whose `O_NONBLOCK` the program had cleared through the world's own
`fcntl_setfl`, that last look was a *blocking* `accept`. With no client coming, the call that
promised to return at its deadline never returned, until the test harness's own time limit killed
the run. A second probe of the same kind found a plain `eventfd_read` on an eventfd made blocking
asleep until the probe wrote to it.

**A busy spin.** A wait for room to send asked the kernel for "writable" and, by mistake, also
for "the peer has closed its writing side" (`EPOLLRDHUP`). That second condition is
**level-triggered**: once true, it is reported on every wait until the socket closes. A server
streaming a large response to a client that had sent its request and then shut down its writing
side was woken at once on every wait, found no room, and waited again: a core at 100% doing
nothing. The effect is easy to reproduce with raw `epoll` on a Unix stream pair whose send buffer
is full and whose peer has shut its writing side. Counting the wakes in 100 ms, in a small program
pinned to one idle core of an AMD Ryzen Threadripper PRO 9975WX under Linux 7.0, two runs gave:

```text
asked EPOLLOUT: 0 wakes in 100 ms
asked EPOLLOUT | EPOLLRDHUP: 486476 wakes in 100 ms      (second run: 486464)
```

Both are bugs of the same rule, stated loosely. The rule below states it exactly.

-----

## 2. The idea: one convention for waiting

**The waiting rule** binds every part.

1. **The plain verb never waits.** `recv`, `send`, `tcp_accept`, `eventfd_read`, `poll`,
   `Threads::lock`, `Processes::wait` answer at once. There is no exception: a call that is only a
   wait has no plain form.
2. **"Nothing yet" is `Ok(None)`**, or `None` from a call that cannot fail. Never `WouldBlock`,
   never `Ok(0)`. A full buffer is "nothing yet" as much as an empty one (`send` with no room,
   `eventfd_write` at the counter's maximum). `Ok(Some(0))` from a stream `recv` into a non-empty
   buffer means the peer closed the connection in order, and only that.
3. **`x_by(.., deadline)` answers exactly what `x` answers**, after waiting until `x` would not
   answer "nothing yet", or until the deadline. At the deadline it answers "nothing yet".
4. **`TimedOut` is never an error** of a world call. A deadline passing is an answer, not a
   failure. `TimedOut` appears only where a peer or the kernel reports one (an unanswered TCP
   handshake).
5. **A deadline is a [`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html)**
   on the world's clock: never an `Option`, never a `Duration`, and the last argument before any
   closure.
6. **That clock never steps.** Every wait compares its deadline with `w.clock().now()` and nothing
   else, so a deadline computed once means the same instant to every call it is passed to.

A plain call is a question; a `_by` call is the same question asked until it has an answer or
time runs out.

```text
   plain call  x(..)                          x_by(.., deadline)

   is there an answer now?                    loop:
     yes --> Ok(Some(answer))                   look = x(..)          (never blocks)
     no  --> Ok(None)   "nothing yet"           Some(v)?        ----> Ok(Some(v))
   an error --> Err(e)                          now() >= deadline? -> Ok(None)
                                                wait until ready or deadline
                                                  (poll, futex, ...)
                                                  deadline       ----> Ok(None)
                                                  ready          ----> loop again
```

Two features of the loop carry the lessons of section 1.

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
| `eventfd_read`, `eventfd_write` | `futex_wait_by`, `spin_wait_by` | none: they only wait |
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
- **The last look is the plain call.** `Host` looks once more at the deadline, so an answer that
  arrived as time ran out is not lost. That look is safe only because the plain call never blocks,
  which section 3c makes true on real descriptors.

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
(chapter [12](12-heterogeneous.md)), still never stalls a plain call.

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
- a descriptor adopted from outside (`LibcFd::from(OwnedFd)`) is set `O_NONBLOCK` at adoption.

*What goes wrong without it:* exactly the hang of section 1. Clearing the flag on a listener turns
the plain `tcp_accept` into a call that sleeps until a client comes, and turns `tcp_accept_by`'s
last look into the same sleep, past its deadline.

### 3e. The deadline is a `Timestamp`, and the wall clock is not consulted

Every deadline is a `Timestamp` read from `w.clock().now()`. On `Host` that clock is
`CLOCK_MONOTONIC` from the process's first read: it never steps. The calendar time (`WallTime`)
is a different type that no wait accepts. *What goes wrong without it:* a deadline computed from
the wall clock turns a 3-second timeout into an hour and 3 seconds when an operator or NTP (the
network time protocol daemon) steps the clock back an hour. Chapter [03](03-time.md) tells the full story.

Under a test clock, the deadline is the test's: `parts! { clock: ManualClock::at(..) }` builds
`Host`'s system-call parts reading that clock. A wait on a real descriptor then computes its time
left on the manual clock and waits that long in real time; advancing the manual clock during the
wait does not end it early. A deadline already passed on the manual clock answers at once.

### 3f. Vendor libraries' blocking calls

A vendor's C library may offer only a blocking entry with no timeout (wait for a device
completion, say). Such an entry is never called on a caller's wait path. Either make its
descriptor non-blocking and wait on it with a deadline through the world (`poll_by`, the poller),
or call the entry on a thread from `w.threads().spawn` and wait for that thread with
`join_by(deadline)` (chapter [04](04-threads.md)).

-----

## 4. Usage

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
and one ahead is waited in real time, because the socket is real.

```rust
use std::{io, time::{Duration, Instant}};

use worldports::prelude::*;
use worldports_host::{ManualClock, parts};

let clock = ManualClock::at("2026-12-11T14:30:00Z");
let w = parts! { clock: clock.clone() };
let (quotes, _feed) = w.net().unix_stream_pair()?;
let mut buf = [0u8; 64];

let passed = w.clock().now(); // a deadline that is already now
let started = Instant::now();
assert_eq!(w.net().recv_by(&quotes, &mut buf, passed)?, None);
assert!(started.elapsed() < Duration::from_millis(500), "at once");

let ahead = w.clock().now() + Duration::from_millis(30);
let started = Instant::now();
assert_eq!(w.net().recv_by(&quotes, &mut buf, ahead)?, None);
assert!(started.elapsed() >= Duration::from_millis(30), "the time left, in real time");
# Ok::<(), io::Error>(())
```

Notice that the manual clock never moved: the 30 ms were measured on it when the wait began and
then waited for real. A test that wants no real waiting at all needs a simulator, which models
the socket too (chapter [05](05-simulation.md)).

-----

## 5. Guarantees and limits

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
- **A wait on a real descriptor is real time.** Under a `ManualClock`, `Host`'s waits wait the time
  left on that clock in real time, and do not watch the clock while they wait.

-----

## 6. Checklist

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

-----

## 7. Further reading

- [`Net`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html) and
  [`Os`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html): every plain call and its
  `_by` form; [`Timestamp`](https://docs.rs/worldports/0.3.0/worldports/struct.Timestamp.html).
- [03 Time](03-time.md): the clock every deadline is read on.
- [04 Threads](04-threads.md): `join_by`, `lock_by` and the other thread waits;
  [08 Net](08-net.md) and [10 Processes and signals](10-processes-signals.md) for the waits of
  those parts; [12 Heterogeneous hosts](12-heterogeneous.md) for `LibraryFd`.
- Linux man pages: [`open(2)`](https://man7.org/linux/man-pages/man2/open.2.html) (open file
  descriptions and `O_NONBLOCK`), [`fcntl(2)`](https://man7.org/linux/man-pages/man2/fcntl.2.html),
  [`recv(2)`](https://man7.org/linux/man-pages/man2/recv.2.html) (`MSG_DONTWAIT`),
  [`preadv2(2)`](https://man7.org/linux/man-pages/man2/preadv2.2.html) (`RWF_NOWAIT`),
  [`accept4(2)`](https://man7.org/linux/man-pages/man2/accept4.2.html),
  [`eventfd(2)`](https://man7.org/linux/man-pages/man2/eventfd.2.html),
  [`poll(2)`](https://man7.org/linux/man-pages/man2/poll.2.html) and
  [`epoll(7)`](https://man7.org/linux/man-pages/man7/epoll.7.html) (level- and edge-triggered).
