# The io_uring ring: work the kernel finishes later, and the books that keep it safe

This chapter covers the completion driver: an `io_uring` ring on the `Os` part. It starts from
first principles (what the two shared rings are, and why the kernel owns a buffer while an
operation is in flight), then builds up worldports' design one rule at a time: slots lent as
claims and kept in books, operations pushed by value, a wait that counts only the program's
completions, linked chains, the fixed-file table and its closing entries, and a drop that never
frees memory the kernel may still write. It ends with NVMe passthrough, which runs on the same
ring. Many of the reasons below are the traces on which a simpler design fails.

-----

## 1. The problem

A feed handler reads SPX options quotes from a socket and sends orders on another. With ordinary
system calls, each receive and each send is one trip into the kernel, and the trip itself costs
more than the copy for a small message. `io_uring` removes most trips: the program writes many
requests into memory it shares with the kernel, makes one call, and later reads the results from
that same memory. Measured for this guide (the program is in section 3d), a no-op operation
through worldports' ring costs about 230 ns when each is submitted and reaped alone, and about
46 ns each when 32 are submitted at once.

But the speed comes from the kernel doing the work *later*, and "later" breaks two things a Rust
programmer takes for granted.

- **The buffer outlives the call.** A receive is handed to the kernel now and filled when a
  datagram arrives. If the program frees or reuses the buffer in between, the kernel writes into
  memory that now belongs to something else. Consider a shutdown path that cancels a receive and
  frees its buffer when the cancel's own completion arrives. A cancel cannot stop a receive the
  kernel has already started, so a microsecond later the datagram lands in memory the allocator has
  handed to the next order-book update: a corrupted book, not a crash, and no borrow checker in
  sight, because the kernel is not Rust.
- **A name is read late.** The kernel looks up an operation's descriptor when it *issues* the
  operation, not when the program writes the request. A server pushes a reply to client A, then
  closes A, and the next client B is accepted into the same slot of the kernel's file table
  before the reply is issued. B receives A's order-book snapshot. This happens on a real ring, not
  only on paper: the second client receives the bytes meant for the first.

worldports' ring is built so that neither can happen in safe code, and so that every rule can be
explained by what goes wrong without it.

-----

## 2. The idea: io_uring from first principles

### 2a. Two rings in shared memory

A **ring buffer** is an array used in a circle, with a **head** index (where the consumer reads
next) and a **tail** index (where the producer writes next). `io_uring_setup(2)` makes two of
them, in memory mapped into both the program and the kernel:

- the **submission queue** (SQ): the program writes **submission entries** (SQEs, one request
  each: "receive on descriptor 7 into this buffer") at the tail; the kernel takes them from the
  head;
- the **completion queue** (CQ): the kernel writes **completion entries** (CQEs, one result each:
  "request 41 finished, 11 bytes") at the tail; the program reads them from the head. By default
  it is twice as deep as the SQ.

Each SQE carries a 64-bit **user data** value that the kernel copies into its CQE untouched, so the
program can tell which request finished. worldports calls it a
[`Token`](https://docs.rs/worldports/0.3.0/worldports/struct.Token.html).

```text
          program (one thread)                          kernel
  ┌──────────────────────────────────────────────────────────────────────────────┐
  │ submission queue (SQ)                                                        │
  │   program writes SQEs at the tail ──►  [ sqe | sqe | sqe |     |     ]  ──► kernel takes
  │                                           head ▲            tail ▲             from the head
  ├──────────────────────────────────────────────────────────────────────────────┤
  │ completion queue (CQ)                                                        │
  │   program reads CQEs from the head ◄── [ cqe | cqe |     |     |     ]  ◄── kernel writes
  │                                           head ▲      tail ▲                   at the tail
  └──────────────────────────────────────────────────────────────────────────────┘
          shared memory: each side moves only its own index, and reads the other's
```

Each side publishes its index with a release store and reads the other's with an acquire load, so
an entry's contents are visible before the index that covers it. One system call,
`io_uring_enter(2)`, tells the kernel "there are new SQEs" and can also wait until some CQEs have
arrived.

### 2b. An operation's life

```text
 push            submit (io_uring_enter)      the kernel works         reap
 ────            ───────────────────────      ────────────────         ────
 SQE written ──► SQE taken by the kernel ──► in flight: the kernel ──► CQE read by the program,
 at the SQ tail  (the program may now        may read or write the     then the CQ head moved
                 reuse the SQE's space)      buffer at any moment      past it
                                                   │
                                     a multishot operation posts a CQE per event
                                     and stays in flight until one says "no more"
```

A **multishot** operation (a receive that completes once per message, say) is one SQE with many
CQEs. Each but the last carries a "more" flag.

### 2c. Who owns the buffer

From the push until the operation's **final** completion is reaped, the buffer belongs to the
kernel. Reading it then can see half-written bytes; writing it can corrupt what the kernel sends;
freeing it lets the kernel write into someone else's memory.

```text
                push                       final CQE posted               CQE reaped
  program's ───────────►  kernel's  ─────────────────────────►  done  ───────────────►  program's
  (fill, read)            (hands off: it may write at any       (the result is          (or back to
                           moment; a cancel does not end it     visible; the kernel     a pool)
                           until the final CQE)                 will not touch it)
```

An analogy, beside the precise rule: a ring is a coat check. You hand over a coat (a buffer) and
get a ticket. The coat is the cloakroom's until you hand the ticket back, and you cannot wear it
meanwhile. If the cloakroom closes for the night, it first waits for every coat still being
brushed in the back, and only then locks the door.

### 2d. Names the kernel reads late

Two kernel features let the program name things by index instead of by pointer or descriptor
number.

- **Registered (fixed) files.** The ring has its own **fixed-file table**; an SQE can name an
  index in it rather than a descriptor number. The table holds its own reference to each file, so
  the program closing its descriptor (and the number being reused) cannot redirect a request. But
  the index is still read when the request is issued: an entry emptied and refilled under a pushed
  request redirects it. The kernel also fills entries of the table itself: an `accept` asked to
  "allocate" puts each new connection into an empty entry of a range it manages.
- **Provided buffers.** Instead of naming a buffer per receive, the program gives the kernel a
  **buffer group**, a pool from which the kernel picks one buffer per arriving message. A
  multishot receive draws from the pool until it is empty, then ends.

A **linked chain** is a run of SQEs the kernel runs in order, each starting after the one before
it succeeds (`IOSQE_IO_LINK`); a failure or a short transfer completes the rest with
`ECANCELED`. A write and its `fsync` are the classic chain. The second operation of a chain is
issued only when the first completes, possibly well after the program has submitted it, and
after the program has already read the first one's completion.

### 2e. A cancel is a request, not a stop

`IORING_OP_ASYNC_CANCEL` asks the kernel to cancel matching operations. Its own CQE says only how
many it found. Each operation it ends posts its own final CQE, with `ECANCELED`, and on Linux 7.0
that CQE is posted **after** the cancel's. An operation already started (a receive copying a
datagram) may simply finish. So "my cancel completed" never means "the buffer is mine again".

-----

## 3. How worldports does it

### 3a. An inert ring, and every call on `Os`

A ring is an `Os::Ring` value made by
[`os.ring_setup(cfg)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_setup)
from a [`RingConfig`](https://docs.rs/worldports/0.3.0/worldports/struct.RingConfig.html): the
SQ depth (`entries`), the receive pool's and send pool's slot counts, each slot's length (rounded
up to a page), the fixed-file table's size, `big_entries` for NVMe, `drop_within`, the drop's
bound, and `sq_poll`, a kernel thread that takes entries as they are pushed, so a submit makes no
system call while that thread is awake. The ring has no methods of its own: every call is a method of `Os` that takes it,
`os.ring_push(&mut ring, op)`. *What goes wrong without it:* a fault point is always a part call
(`os.ring_push`), and a simulator implements one trait; a ring with methods of its own would be a
second door that neither sees. Two more calls make a ring with a rule of its own, which its type
carries: `ring_setup_single_issuer`, a ring only its maker's thread enters, and
`ring_setup_polled`, one whose completions are polled from a drive. On `Host` the ring is
[`LibcRing`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcRing.html), which
maps both queues and its slots itself and registers the slots with the kernel, so the kernel reads
and writes the same pages for the ring's whole life and the ring alone decides when that ends.

### 3b. Claims, and the books

The ring never hands the program a pointer into its memory. It hands out **claims**: small values
holding an index, a generation and the ring's identity, and no address.

| Claim | Names | Copy? | Given back by |
|---|---|---|---|
| [`Slot`](https://docs.rs/worldports/0.3.0/worldports/struct.Slot.html) | one page-aligned slot of the ring's memory | no | pushing it in an operation, or `ring_give_back` |
| [`FixedFile`](https://docs.rs/worldports/0.3.0/worldports/struct.FixedFile.html) | one entry of the fixed-file table | no | `ring_unregister` |
| [`Group`](https://docs.rs/worldports/0.3.0/worldports/struct.Group.html) | a receive pool | yes | nothing: a pool lives as long as its ring |

The ring keeps **books**: for each slot, a state and a lend **generation**; for each table entry,
its state, a generation and a count of the operations naming it; for each operation in flight,
what it holds. Every call that takes a claim checks it against the books before it changes
anything.

```text
                    ring_take_slot                    ring_push(op with the slot)
   send pool ─────────────────────► lent (a claim) ───────────────────────────► kernel ──┐
      ▲   ▲                          │       ▲                                              │ final
      │   │   ring_give_back(slot)   │       │ completion.take_slot()                       │ completion
      │   └──────────────────────────┘       └──────────────────────────────── done ◄──────┘
      │                                                                         │ completion
      │   every slot returned (a completion dropped, a claim given back):       │ dropped
      │     1. tops up the receive pool it last left, if that pool is short     │
      │     2. else the setup's receive pool, if short                          │
      └──── 3. else goes back to the send pool ◄────────────────────────────────┘

   receive pool (a Group) ── the kernel picks a slot per message ──► kernel ──► done
```

The rules, each with what goes wrong without it:

- **A slot is in exactly one place**: a pool, lent to the program, in the kernel's hands, or done
  (lent to the program by a completion). *Without it:* the kernel and the program could both hold
  one slot, which is section 1's corruption.
- **A slot's bytes are reached only through its ring**:
  [`ring_fill`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_fill),
  `ring_fill_at`, `ring_set_len` and
  [`ring_slot_bytes_mut`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_slot_bytes_mut)
  take `&mut ring` and the claim. *Without it:* a slot holding a pointer, kept past its ring,
  would let safe code write into unmapped memory. A claim of a dropped ring reaches nothing.
- **Every call checks the claim's state and its generation.** The generation moves every time the
  slot is lent. *Without the generation:* an `unsafe` copy of a claim, kept across a give-back and
  a new lend, finds the state "lent" again and is accepted, and the kernel owns a slot the program
  also holds. A check of the state alone accepts exactly this trace.
- **A claim of another ring is refused** with `InvalidInput`, handed back. Each ring's identity is
  a process-wide counter that is never reused.
- **Dropping a claim is a bug.** A claim holds no pointer, so its drop cannot return what it
  names. In a debug build the drop panics at the caller's line; in a release build the slot (or
  the table entry, with its descriptor open) is lost until the ring drops, and counted in
  [`RingStats`](https://docs.rs/worldports/0.3.0/worldports/struct.RingStats.html)'s `lost_slots`
  or `lost_fixed_files`.

```rust
use worldports::{HandBackError, RingConfig, prelude::*};
use worldports_host::Host;

let os = Host.os();
let small = RingConfig { entries: 8, recv_slots: 2, send_slots: 2, files: 2, ..RingConfig::default() };
let (mut a, mut b) = (os.ring_setup(small.clone())?, os.ring_setup(small)?);

let slot = os.ring_take_slot(&mut a)?.expect("a send slot");
let refused = os.ring_give_back(&mut b, slot).unwrap_err(); // another ring's claim
assert_eq!(refused.error.kind(), std::io::ErrorKind::InvalidInput);
os.ring_give_back(&mut a, refused.value).map_err(HandBackError::into_error)?; // handed back whole: home
assert_eq!(os.ring_stats(&a)?.lent, 0);
# Ok::<(), std::io::Error>(())
```

Notice that the refusal hands the claim back: nothing was lost, and nothing was dropped.

### 3c. Operations by value, and refusals that hand them back

A [`RingOp`](https://docs.rs/worldports/0.3.0/worldports/struct.RingOp.html) is one operation:
its kind, whose operands are claims, and the caller's `Token`. Its constructors are the complete
list (`recv`, `recv_multishot`, `recv_msg`, `recv_zc`, `send`, `send_to`, `send_msg`, `accept`,
`accept_multishot`, `connect`, `shutdown`, `read`, `write`, `read_fixed`, `write_fixed`, `fsync`,
`sync_file_range`, `poll_add`, `poll_multishot`, `futex_wait`, `futex_wake`, the NVMe operations,
`timeout`, `cancel`, `cancel_fixed_file`, `nop`). An operation that carries a slot owns its claim, and it borrows each `FixedFile` it
names, so a fixed file cannot be unregistered while an unpushed operation names it (`E0505`).

[`ring_push`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_push) takes
the operation **by value**. A refusal answers
[`HandBackError`](https://docs.rs/worldports/0.3.0/worldports/struct.HandBackError.html): the
reason, and the operation back, slot and all.

| Refusal | When | What the program does |
|---|---|---|
| `ResourceBusy` | the SQ is full, or as many operations as the CQ holds are outstanding | submit, then push again: [`ring_push_or_submit`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_push_or_submit) does this once |
| `InvalidInput` | a foreign or stale claim; an NVMe operation the ring cannot bound (section 3i) | a bug: give the slot back, report the error |
| `Unsupported` | an operation the world does not run; NVMe on a namespace with metadata; on a polled ring, a `PolledRefusal` | take another path |
| `PermissionDenied` (`OtherIssuer`) | a ring made by `ring_setup_single_issuer`, used off its maker's thread, which only `unsafe` code can do | a bug |
| `Forked` | in a forked child | nothing on this ring will ever work ([16](16-fork.md)) |

There is deliberately no conversion from `HandBackError` into `io::Error`, so `?` on a push does
not compile. *What goes wrong with it:* `?` would drop the refused operation, and with it the
send's slot.

```rust,compile_fail,E0277
use std::io;

use worldports::{RingOf, RingOp, Slot, Token, World, prelude::*};

fn send<W: World>(w: &W, ring: &mut RingOf<W>, file: &worldports::FixedFile, slot: Slot) -> io::Result<()> {
    w.os().ring_push(ring, RingOp::send(file, slot, Token(2)))?; // the refused slot would be dropped
    Ok(())
}
```

The program decides instead: take the slot out with `RingOp::into_slot` and give it back, or, for
an operation that carries no slot (a receive), give it up in one line with
`.map_err(HandBackError::into_error)?`. `into_error` exists only where the value is a claim or
carries one, and in a debug build it names the caller's line if a claim is dropped through it.

### 3d. Submitting, and a wait that counts only the program's completions

[`ring_submit`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_submit)
hands the kernel everything pushed and answers how many it took. It never waits.
[`ring_enter_by(&mut ring, wait_for, deadline)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_enter_by)
submits too, then waits until `wait_for` completions are ready, `Ok(None)` at the deadline. There
is no plain `ring_enter`: a submit always has an answer, so by the waiting rule ([02](02-waiting.md))
the only waiting form is the `_by` one. The deadline is read on the world's clock, so a simulated
world moves time past it without waiting.

`ring_enter_by` counts **only the program's completions**. The ring has completions of its own
(the cancels it pushes for a closing entry, section 3g), which `ring_next` consumes and never
lends. *What goes wrong without this rule:* a closing entry's repeated cancel completes at once,
that completion satisfies `wait_for = 1`, the call returns, `ring_next` finds nothing of the
program's, and the loop goes round again: a busy spin at full CPU in what the contract calls a
wait. So the wait asks the kernel for enough completions to cover the ring's own, and the
repeated cancel is pushed again only after some other completion (or at most once per
`ring_enter_by`).

The numbers in section 1 come from this program, built in release (fat LTO, one codegen unit,
rustc 1.100.1) and pinned to one idle core with `taskset -c 6`, on an AMD Ryzen Threadripper PRO
9975WX under Linux 7.0: the best of five passes of 200,000 no-ops for each batch size. It is
`no_run` here because it takes about a second.

```rust,no_run
use std::time::{Duration, Instant};

use worldports::{RingConfig, RingOp, Token, prelude::*};
use worldports_host::Host;

let os = Host.os();
let mut ring = os.ring_setup(RingConfig { entries: 64, recv_slots: 1, send_slots: 1, files: 1, ..RingConfig::default() })?;
for batch in [1u32, 8, 32] {
    let rounds = 200_000 / batch;
    let mut best = Duration::MAX;
    for _trial in 0..5 {
        let start = Instant::now();
        for _ in 0..rounds {
            for i in 0..batch {
                os.ring_push(&mut ring, RingOp::nop(Token(u64::from(i)))).map_err(|e| e.error)?;
            }
            os.ring_enter_by(&mut ring, batch, Host.clock().now() + Duration::from_secs(1))?;
            while let Some(c) = os.ring_next(&mut ring)? {
                let _ = c.token();
            }
        }
        best = best.min(start.elapsed());
    }
    let per_op = best.as_nanos() as f64 / f64::from(rounds * batch);
    println!("batch {batch:>2}: {per_op:.1} ns per NOP (push, enter, reap), best of 5 x {} ops", rounds * batch);
}
# Ok::<(), std::io::Error>(())
```

```text
batch  1: 229.8 ns per NOP (push, enter, reap), best of 5 x 200000 ops
batch  8: 64.7 ns per NOP (push, enter, reap), best of 5 x 200000 ops
batch 32: 45.6 ns per NOP (push, enter, reap), best of 5 x 200000 ops
```

A second process gave 229.9, 64.8 and 45.9 ns. The fixed cost of `io_uring_enter` is spread over
the batch: most of the cost is per enter, not per operation.

### 3e. Completions, lent one at a time

[`ring_next(&mut ring)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_next)
answers the next completion, `Ok(None)` when none is posted. A
[`Completion`](https://docs.rs/worldports/0.3.0/worldports/trait.Completion.html) **borrows the
ring** until it is dropped, so no other ring call compiles while it lives (`E0499`), and its drop
moves the CQ head past it and returns its slot to a pool. This is a **lending** design: the bytes
of a receive are read in place, from the slot, through `c.bytes()`, and nothing is copied unless
the program copies it.

- `token()` and `result()`: which operation, and its bytes moved or its error (`ECANCELED` for
  one cancelled, `TimedOut` for a timeout that fired).
- `more()`: a multishot operation will complete again. When it is false, the operation is over and
  must be pushed again to continue.
- `no_buffers()`: a receive ended because its pool was empty. That is back-pressure, not failure:
  re-arm once completions have returned their slots. A noisy socket can be given a pool of its own
  with [`ring_new_recv_group`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_new_recv_group),
  so its burst cannot empty the others'; [`ring_recv_group`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_recv_group)
  answers the pool the ring was made with (its `recv_slots`), for a receive that needs no pool of its own.
- `take_slot()`: keep the completion's slot as a claim, its bytes intact, to fill a reply into.
  Answers once. *Why the top-up rule in section 3b:* the common reply path takes a received slot
  and sends it. If a sent slot went back to the send pool, each reply would move one slot out of
  the receive pool, until every multishot receive ended at once on an empty pool.
- `take_fixed_file()`: an accepted socket's `FixedFile`. One not taken is unregistered, and the
  socket closed, when the completion drops.

### 3f. Chains: all or none

[`ring_push_chain(&mut ring, [op1, op2, ..])`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_push_chain)
pushes `N` operations linked, or none of them.

```text
 ring_push_chain([write(wal, slot), fsync(wal)])
      │
      ├─ check every operation first: each claim's ring, state and generation; no slot twice;
      │  no multishot; room for all N in the SQ        ── any fails ──► refused, the chain handed back
      ▼
   write ──ok──► fsync ──ok──► both complete in order
      │
      └─ fails or is short ──► fsync completes with ECANCELED: a short write is never made to
                               look durable by the sync after it
```

- **Checked whole before anything changes.** *Without it:* a chain refused half-way would have
  handed half its slots to the kernel and the other half back.
- **One slot twice is refused.** Safe code cannot build such a chain, but two `unsafe` copies of
  one claim at one generation both pass the per-slot check; without the repeat check the kernel
  owns one slot twice, in a trace of four steps.
- **No multishot in a chain.** A multishot never reaches a final completion on its own, so
  nothing linked after it would run, and as a link it would be issued out of the program's sight.
- **A refused chain has no `into_error`.** `[RingOp; N]` may carry several slots, and each must
  be given back by hand (example in section 4).

### 3g. The fixed-file table: register, unregister, and the closing entry

[`ring_register(&mut ring, &fd)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_register)
puts a descriptor into an empty entry of the ring's range and answers its `FixedFile`; the
program may close its own descriptor at once. Every operation names a `FixedFile`, never a
borrowed descriptor. The table has `files` entries for the ring and as many again that the kernel
fills itself, for `accept`.

[`ring_unregister(&mut ring, file)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.ring_unregister)
gives the entry up, but never empties it while an operation still names it:

```text
   empty ──ring_register──► open (file A) ──ring_unregister──┬── no operation names it ──► emptied now
                              │          (generation += 1)  │
              each operation pushed                         └── count > 0 ──► CLOSING, still holding A:
              naming the entry: count += 1;                       the ring pushes cancel_fixed_file and
              its final completion: count -= 1                    submits; it repeats the cancel while a
                                                                  linked operation naming the entry has
                                                                  not ended
                                                                        │
                                                                        │ the last naming completion
                                                                        ▼ is reaped (inside ring_next)
                                                                   emptied ──► empty
              (an empty-out the kernel refuses leaves the entry closing for good,
               counted in RingStats::stuck_entries, until the ring drops)
```

Each rule here stands in place of a simpler alternative that fails:

- *Emptying the entry at once* lets a pushed operation, or a chain's second one, read the index
  late; the kernel's `accept` puts the next client there, and the operation acts on the wrong
  client (section 1's misdirected reply).
- *Moving the generation when the entry is refilled*, not at unregister, misses the kernel's own
  range, which it refills without asking the ring; moved at unregister, every old copy of the
  claim is stale from that call on.
- *Unregistering without a cancel* never empties an entry an armed multishot receive names, and
  *cancelling once* misses a chain's second operation, which has no file until it is issued: so
  the ring repeats the cancel until every linked operation naming the entry has ended.

**Cost:** an unregistered descriptor closes when its last operation completes, one completion
round after `ring_unregister`, not at the call. A chain whose *first* operation names another
file and never completes still holds the entry: the program cancels that first operation.

### 3h. The drop: drain, or keep everything

```text
   drop(ring) ──► cancel everything in flight ──► submit, reap, return slots ──┐
                                                                               │
           ┌──────────── no operation in flight ◄──────────────────────────────┤
           ▼                                                                   │ drop_within passed,
   empty the table, unmap the slots, close the ring                            ▼ an operation in flight
                                                     keep the ring whole: its descriptor open, its
                                                     memory mapped; report Leaked::Ring { in_flight }
```

- **It waits for every operation in flight** before it unmaps, because a cancel cannot stop
  a started operation (section 2e). *What goes wrong otherwise:* unmapping on the cancel's
  completion, while the operation it targeted still runs, gives section 1's corrupted book.
- **It never waits for claims the program holds.** They are the program's, and inert once the
  ring is gone. *Otherwise:* a drain that waited for them could wait for ever.
- **Its wait is bounded by `drop_within`** (default one second). Sockets, pipes and eventfds end
  at once when cancelled, but a file operation on storage that has stopped answering may not. Past
  the bound the ring is **kept whole**: its descriptor stays open and its slots mapped, so nothing
  the stuck operation depends on changes, and the leak is reported to the `Kernel`'s `leak` hook
  (the method through which `Host`'s parts tell their kernel of a resource kept for the rest of
  the process; chapter [01](01-worlds.md), section 3e, introduces the `Kernel`) as
  [`Leaked::Ring`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.Leaked.html), one
  variant of the enum that names each kind of kept resource. The
  repository's test refuses the drain's waits through a kernel, drops a ring with a receive in
  flight, and sees no unmap and one `Leaked::Ring { in_flight: 1 }`.
- **A close is the drop's work as a call.** `ring_close(ring)` cancels what is in flight and
  hands the ring back with `ResourceBusy` while any of it has not ended; `ring_close_by` waits
  until its deadline. An event loop that closes its rings so never waits in a drop.
- **In a forked child the drop does nothing**, and every call answers `Forked`: the queues are
  shared mappings, so a child's drop would act on the parent's ring ([16](16-fork.md)).

### 3i. NVMe passthrough

An NVMe drive's **namespace** is a span of blocks of one size (the **LBA size**, often 512 or 4096
bytes). Linux exposes each namespace as a block device (`/dev/nvme0n1`) and as a **character
device** (`/dev/ng0n1`) through which a program can send raw NVMe commands; on a ring this is
`IORING_OP_URING_CMD`, which needs 128-byte SQEs (`RingConfig::big_entries`).

The danger: in an NVMe command the transfer length lives in the command words, and the kernel's
passthrough checks neither it nor the memory address against the buffer. A block count past the
slot makes the device write past the slot. So the typed operations,
[`RingOp::nvme_read`](https://docs.rs/worldports/0.3.0/worldports/struct.RingOp.html#method.nvme_read),
`nvme_write` and `nvme_flush`, are safe only because everything that sets the length is the
ring's, read from the device itself:

- [`NvmeNamespace`](https://docs.rs/worldports/0.3.0/worldports/struct.NvmeNamespace.html) has no
  safe constructor. Only
  [`os.nvme_namespace(&fd)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.nvme_namespace)
  makes one, from the character device, reading its device number, namespace id, LBA size and
  metadata format. *Otherwise:* a namespace forged with `lba_size: 512` for a 4096-byte drive
  makes the device move eight times the slot.
- The push refuses (`InvalidInput`) a namespace read from another device than the fixed file's
  (two drives' first namespaces are both id 1), a ring without `big_entries`, a length that is not
  a whole number of blocks, and more than 65,536 blocks (the command's count is a 16-bit field;
  65,537 would be written as 1). It refuses a namespace formatted with metadata (`Unsupported`):
  the device would move more than the slot.
- The ring sets the data address and length from the slot, and the metadata fields to zero.
- [`RingOp::nvme_raw`](https://docs.rs/worldports/0.3.0/worldports/struct.RingOp.html#method.nvme_raw)
  sends any NVMe command, and is `unsafe`: its caller promises the command moves at most the
  slot's length and no metadata.
- A namespace reformatted while a ring holds it is outside the contract: read it again after any
  format.
- The program never states a block count or an address: it sets the slot's length with
  `ring_set_len` (a whole number of blocks), and the ring derives both from the slot and the
  namespace it read. The completion's `nvme()` answers the device's status word.
- Identify, an admin command, is not a ring operation:
  [`os.nvme_identify(&fd, cns)`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.nvme_identify)
  reads it at open.

A successful `nvme_flush` is a durability point for every write the namespace completed before
it was pushed ([04](04-files.md) lists the others).

The NVMe path has been tested for its books, its refusals and its command encoding, but has not
yet run against a real drive ([08](08-heterogeneous.md) lists what has not), so this chapter shows
no example of it.

-----

## 4. Usage

**A write and its sync, in one submit.** A log record written and made durable by a linked chain,
then read back.

```rust
use std::time::Duration;

use worldports::{HandBackError, MemfdFlags, RingConfig, RingOp, RwFlags, SyncKind, Token, prelude::*};
use worldports_host::Host;

const WROTE: Token = Token(1);
const SYNCED: Token = Token(2);
const READ: Token = Token(3);

let os = Host.os();
let soon = || Host.clock().now() + Duration::from_secs(5);
let mut ring = os.ring_setup(RingConfig { entries: 8, recv_slots: 2, send_slots: 2, files: 2, ..RingConfig::default() })?;
let memfd = os.memfd_create(c"guide-wal", MemfdFlags::CLOEXEC)?;
let wal = os.ring_register(&mut ring, &memfd)?;

let mut slot = os.ring_take_slot(&mut ring)?.expect("a send slot");
os.ring_fill(&mut ring, &mut slot, b"SPX 4500P")?;
let chain = [RingOp::write(&wal, Some(0), slot, RwFlags::empty(), WROTE), RingOp::fsync(&wal, SyncKind::Data, SYNCED)];
if let Err(HandBackError { error, value }) = os.ring_push_chain(&mut ring, chain) {
    for op in value {
        if let Some(slot) = op.into_slot() {
            os.ring_give_back(&mut ring, slot).map_err(HandBackError::into_error)?; // every slot goes home
        }
    }
    return Err(error);
}
assert_eq!(os.ring_enter_by(&mut ring, 2, soon())?, Some(2)); // both submitted, both done
let mut done = Vec::new();
while let Some(c) = os.ring_next(&mut ring)? {
    done.push((c.token(), c.result()?));
}
assert_eq!(done, [(WROTE, 9), (SYNCED, 0)]);

let slot = os.ring_take_slot(&mut ring)?.expect("a send slot");
os.ring_push_or_submit(&mut ring, RingOp::read(&wal, Some(0), slot, RwFlags::empty(), READ))
    .map_err(|refused| refused.error)
    .expect("room for one read"); // a shortcut for the example: real code gives the slot back, as the chain example does
os.ring_enter_by(&mut ring, 1, soon())?;
let c = os.ring_next(&mut ring)?.expect("the read");
assert_eq!(c.bytes(), b"SPX 4500P"); // read in place, from the slot
drop(c); // the slot goes back to a pool

os.ring_unregister(&mut ring, wal).map_err(HandBackError::into_error)?;
# Ok::<(), std::io::Error>(())
```

Notice that the refused chain's slots are given back one by one, and that `c.bytes()` borrows the
slot: the completion has to be dropped before the next ring call compiles.

**Receive, reply in place, and unregister under a live receive.** A multishot receive on one end
of a socket pair, a reply written into the received slot and sent back, then the socket
unregistered while the receive is still armed.

```rust
use std::time::Duration;

use worldports::{HandBackError, RingConfig, RingOp, Token, prelude::*};
use worldports_host::Host;

const QUOTES: Token = Token(1);
const REPLY: Token = Token(2);

let (net, os) = (Host.net(), Host.os());
let soon = || Host.clock().now() + Duration::from_secs(5);
let (venue, desk) = net.unix_stream_pair()?;
let mut ring = os.ring_setup(RingConfig { entries: 8, recv_slots: 4, send_slots: 2, files: 2, ..RingConfig::default() })?;
let feed = os.ring_register(&mut ring, &desk)?;
let group = os.ring_recv_group(&ring)?;
os.ring_push_or_submit(&mut ring, RingOp::recv_multishot(&feed, group, QUOTES))
    .map_err(HandBackError::into_error)?; // a receive carries no slot: nothing to give back
os.ring_submit(&mut ring)?;

net.send(&venue, b"SPXW 6100C 9.80")?;
os.ring_enter_by(&mut ring, 1, soon())?;
let mut reply = {
    let mut c = os.ring_next(&mut ring)?.expect("the quote");
    assert_eq!((c.token(), c.bytes()), (QUOTES, &b"SPXW 6100C 9.80"[..]));
    assert!(c.more()); // the multishot receive stays armed
    c.take_slot().expect("the quote's slot")
};
os.ring_fill(&mut ring, &mut reply, b"ACK 6100C")?;
if let Err(refused) = os.ring_push_or_submit(&mut ring, RingOp::send(&feed, reply, REPLY)) {
    if let Some(slot) = refused.value.into_slot() {
        os.ring_give_back(&mut ring, slot).map_err(HandBackError::into_error)?;
    }
    return Err(refused.error);
}
os.ring_enter_by(&mut ring, 1, soon())?;
let sent = os.ring_next(&mut ring)?.expect("the reply").result()?;
assert_eq!(sent, 9);
let mut buf = [0u8; 16];
assert_eq!(net.recv_by(&venue, &mut buf, soon())?, Some(9));
assert_eq!(&buf[..9], b"ACK 6100C");

// The receive still names the entry, so it closes rather than empties.
os.ring_unregister(&mut ring, feed).map_err(HandBackError::into_error)?;
assert_eq!(os.ring_stats(&ring)?.closing, 1);
os.ring_enter_by(&mut ring, 1, soon())?; // the ring's cancel ends the receive
let mut ended = Vec::new();
while let Some(c) = os.ring_next(&mut ring)? {
    ended.push((c.token(), c.result().map_err(|e| e.raw_os_error()), c.more()));
}
assert_eq!(ended, [(QUOTES, Err(Some(125)), false)]); // ECANCELED, and no more
assert_eq!(os.ring_stats(&ring)?.closing, 0); // emptied as its last completion was reaped
# Ok::<(), std::io::Error>(())
```

Notice three things: the reply reused the received slot with no copy and no new allocation; the
program saw only its own completions, never the ring's cancel; and the entry emptied inside
`ring_next`, at the reap of the last operation naming it.

-----

## 5. Guarantees and limits

**worldports promises:**

- In safe code, the kernel never writes memory the program can reach, and the program never
  reaches memory the kernel may write: a slot is in exactly one place, checked by state and
  generation at every call.
- No slot is unmapped while an operation that could write it is in flight; past `drop_within` the
  ring is kept whole and reported, never freed.
- An operation acts on the file registered at its index when it was pushed, never on one
  registered there later, by the ring or by the kernel's accept.
- A refused push, chain, give-back or unregister hands its value back whole.
- `ring_enter_by` waits for the program's completions only, and ends by its deadline on the
  world's clock.
- The ring's protocol was model-checked with TLA+: the slots, the drop, the table, and the
  closing entry under both orders in which the kernel may issue a link.

**It does not promise:**

- Protection from `unsafe` copies of a claim that is still held: two live copies at the current
  generation look the same to any check. The generation is 32 bits, so a copy kept across 2^32
  lends of one slot is not caught.
- That an unregistered descriptor closes at the call: it closes when its last operation ends.
- That the drop frees everything: a ring whose operation never finishes is kept for the life of the
  process.
- Anything about a namespace reformatted while a ring holds it.
- That the ring's own memory orderings are model-checked by TLA+: the model is sequentially
  consistent. The orderings on the queue indices are checked by the repository's
  [loom](https://crates.io/crates/loom) tests instead.
- That a polled ring (`ring_setup_polled`) takes every operation: it serves reads and writes on
  drives with poll queues, and refuses the rest with a `PolledRefusal`.

-----

## 6. Checklist

- Every `Slot` the program takes is pushed or given back on every path, the error paths
  included; debug builds panic on a dropped claim, so tests find the paths that leak.
- No `?` on a push: refused operations are taken apart with `into_slot`, or, for slot-free
  operations, given up with `.map_err(HandBackError::into_error)`.
- A refused chain's slots are given back one by one.
- A `Completion` is dropped promptly: it borrows the ring, and its slot returns on drop. Copy
  out only what must outlive it.
- A multishot receive is re-armed when `more()` is false, and `no_buffers()` is treated as
  back-pressure.
- A write that must be durable is chained with an `fsync` (or followed by one), never trusted
  on its own completion.
- `drop_within` is set for the storage the ring drives, and the `Leaked::Ring` report is
  watched in production.
- NVMe operations use the typed forms; `nvme_raw` only with a `# Safety` argument for the
  command's length.

-----

## 7. Further reading

- docs.rs: [`Os`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html) (the `ring_*`
  calls), [`RingConfig`](https://docs.rs/worldports/0.3.0/worldports/struct.RingConfig.html),
  [`RingOp`](https://docs.rs/worldports/0.3.0/worldports/struct.RingOp.html),
  [`Completion`](https://docs.rs/worldports/0.3.0/worldports/trait.Completion.html),
  [`Slot`](https://docs.rs/worldports/0.3.0/worldports/struct.Slot.html),
  [`FixedFile`](https://docs.rs/worldports/0.3.0/worldports/struct.FixedFile.html),
  [`HandBackError`](https://docs.rs/worldports/0.3.0/worldports/struct.HandBackError.html),
  [`RingStats`](https://docs.rs/worldports/0.3.0/worldports/struct.RingStats.html),
  [`NvmeNamespace`](https://docs.rs/worldports/0.3.0/worldports/struct.NvmeNamespace.html),
  [`RingIdentity`](https://docs.rs/worldports/0.3.0/worldports/struct.RingIdentity.html) (for a
  world that implements its own ring), and
  [`LibcRing`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcRing.html).
- In this guide: [02 The waiting rule](02-waiting.md); [04 Files](04-files.md) for durability points;
  [05 Net](05-net.md) for the sockets a ring serves; [16 Fork](16-fork.md);
  [17 Conformance](17-conformance.md) for the cases a world's own ring must pass.
- Man pages: [`io_uring(7)`](https://man7.org/linux/man-pages/man7/io_uring.7.html),
  [`io_uring_setup(2)`](https://man7.org/linux/man-pages/man2/io_uring_setup.2.html),
  [`io_uring_enter(2)`](https://man7.org/linux/man-pages/man2/io_uring_enter.2.html),
  [`io_uring_register(2)`](https://man7.org/linux/man-pages/man2/io_uring_register.2.html).
- Outside references: Jens Axboe,
  [Efficient IO with io_uring](https://kernel.dk/io_uring.pdf), the original design paper;
  [Lord of the io_uring](https://unixism.net/loti/), a tutorial;
  the [TLA+ home page](https://lamport.azurewebsites.net/tla/tla.html) for the model checker.
