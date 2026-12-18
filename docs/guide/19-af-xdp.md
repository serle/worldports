# AF_XDP: frames between a network card and the program, through memory they share

This chapter covers `AF_XDP` sockets on the `Net` part. An `AF_XDP` socket moves whole Ethernet
frames between one queue of a network card and the program without a system call per frame and,
on a driver that supports it, without a copy. The chapter starts from first principles (the
memory, the four rings, who owns a frame when), then shows what worldports gives for it: six
calls, three resources, and a token per frame that makes the ownership rules something the
compiler and one comparison check.

-----

## 1. The problem

A feed handler that reads SPX options quotes from a UDP socket pays, for every datagram, a
system call, the kernel's protocol stack, and a copy into the program's buffer. `AF_XDP` removes
all three for the frames the program asks for. The card's driver hands a frame to a small
program in the kernel (an *XDP program*) before the stack sees it; that program redirects the
frame to a socket; and the socket delivers it by writing sixteen bytes into memory the program
already has mapped.

The price is that the program now shares memory with the kernel, and a frame's bytes belong to
one side or the other at every moment. Nothing in C stops a program from reading a frame the
card is still writing, or giving the kernel the same buffer twice. The second half of this
chapter is about making those mistakes hard.

## 2. First principles

### 2a. The UMEM and its chunks

A **UMEM** is one run of the program's memory that it registers with the kernel for packet
data. The kernel pins its pages, so they stay in RAM and the card can be told their addresses.

The UMEM is cut into equal **chunks**, 2048 or 4096 bytes each. One chunk holds one frame. A
chunk is named by its **address**: its offset in bytes from the start of the UMEM, so the third
chunk of a UMEM of 4096-byte chunks has the address 8192.

```text
 the UMEM: one mapping, registered once
 ┌──────────┬──────────┬──────────┬──────────┬───────────┬──────────┐
 │ chunk 0  │ chunk 1  │ chunk 2  │ chunk 3  │    ...    │ chunk N-1│
 └──────────┴──────────┴──────────┴──────────┴───────────┴──────────┘
 addr 0      4096       8192       12288                   (N-1)*4096
```

Every chunk is, at any moment, in exactly one place: with the program, on a ring on its way to
the kernel, with the kernel, or on a ring on its way back. The number of chunks is therefore the
most frames that can be in flight in both directions together.

### 2b. The four rings

A **ring** is a fixed array of slots with two counters, shared between exactly one writer (the
*producer*) and one reader (the *consumer*). The producer writes slots and then advances its
counter; the consumer reads slots up to that counter and then advances its own. No lock is
needed, and no system call: both sides only read and write memory.

An `AF_XDP` socket has four rings. Two carry chunks *to* the kernel and two carry them *back*:

| Ring | Producer | Consumer | An entry is | It means |
|---|---|---|---|---|
| **fill** | program | kernel | a chunk address | "receive a frame into this chunk" |
| **rx** | kernel | program | address, length | "a frame arrived: here it is" |
| **tx** | program | kernel | address, length | "send these bytes" |
| **completion** | kernel | program | a chunk address | "that frame is sent: the chunk is yours again" |

```text
            program                                   kernel
   ┌──────────────────────┐   fill: addresses   ┌──────────────────┐
   │  chunks it holds     │ ──────────────────▶ │ receives a frame │
   │                      │ ◀────────────────── │ into each chunk  │
   │                      │   rx: addr + len    └──────────────────┘
   │                      │
   │                      │   tx: addr + len    ┌──────────────────┐
   │                      │ ──────────────────▶ │ sends the bytes  │
   │                      │ ◀────────────────── │                  │
   └──────────────────────┘ completion: address └──────────────────┘
```

So a chunk goes round one of two loops. To receive: the program puts its address on the fill
ring, and later finds it on the rx ring with a frame in it. To send: the program writes a frame
into a chunk, puts it on the tx ring, and later finds its address on the completion ring. A
completion means only that the chunk is free again, not that the frame reached anyone.

### 2c. Copy and zero-copy

In **zero-copy** mode the card receives straight into the chunks and sends straight from them.
Only some drivers have it. In **copy** mode the kernel copies each frame between its own buffer
and the chunk; every driver has that. The rings and the rules are the same in both. A program
asks for a mode when it binds, and must then read back which one the kernel granted, because the
answer depends on the driver.

### 2d. Kicks

Putting a frame on the tx ring does not send it: something has to make the kernel look. That is
a **kick**, a `sendto` with no data. The receive side has one too, a `recvfrom` with no buffer,
for drivers that stop looking at the fill ring. With the **need-wakeup** option the kernel sets
a flag in the ring's shared memory whenever it has stopped and needs a kick, so the program
kicks only then, and a busy socket makes almost no system calls.

### 2e. Steering

A socket bound to a queue receives nothing until an XDP program attached to the interface
redirects that queue's frames to it, through a map from queue number to socket. Loading and
attaching that program is the work of a BPF library. worldports does not do it: it gives the
socket, and the loader takes the socket's descriptor.

## 3. How worldports does it

### 3a. Eight calls and three resources

The calls are methods of `Net`, told to the world like every other:

| Call | What it makes or reads |
|---|---|
| `xdp_umem(&XdpUmemConfig)` | maps the memory and registers it: a `XdpUmem` |
| `xdp_umem_over(map, offset, &XdpUmemConfig)` | registers memory the caller mapped, and takes the mapping: a `XdpUmem` (section 3d) |
| `unsafe xdp_umem_over_raw(memory, &XdpUmemConfig)` | registers memory worldports did not map, which the caller keeps mapped |
| `xdp_bind(&umem, &XdpBind)` | a socket on one queue, with its four rings mapped: its two halves |
| `xdp_kick_tx(&tx)` | makes the kernel look at the tx ring |
| `xdp_kick_rx(&rx)` | makes the driver look at the fill ring |
| `xdp_statistics(&half)` | the socket's counters: its drops |
| `xdp_options(&half)` | whether zero-copy was granted |

A bound socket comes as two values. `XdpRx` holds the rx and fill rings, and `XdpTx` holds the
tx and completion rings. Each is `Send`, so a receive thread and a transmit thread can own one
each, and every burst takes `&mut self`, which is the rings' one-producer, one-consumer rule
checked by the compiler. The socket closes when both halves are dropped.

The data path is **not** a call. `fill`, `receive`, `transmit` and `complete` are methods of the
halves: they read and write the mapped rings and return. They make no system call, take no
lock, allocate nothing, and tell no world, so an observer counts the kicks and never sees a
frame.

### 3b. The frame token

A `Frame` is a token for one chunk. It is the only way to the chunk's bytes, and it cannot be
copied:

- the UMEM hands out each chunk's token once (`umem.issue`);
- `umem.bytes(&frame)` and `umem.bytes_mut(&mut frame)` borrow the token, so two threads cannot
  write one chunk;
- giving a chunk to the kernel (`rx.fill`, `tx.transmit`) consumes its token, so the program
  cannot touch a chunk the kernel has;
- the kernel returning a chunk (`rx.receive`, `tx.complete`) is the only way a token comes back.

Tokens travel in three fixed-size containers, which hold no heap memory: `Frames<N>` (free
chunks), `Received<N>` (frames that arrived, each with its offset and length) and `Outgoing<N>`
(frames to send). A burst moves as many entries as fit and says how many; what did not fit stays
in the container.

A token also carries its UMEM's **tag**, a 16-bit number unique in the process, so that a chunk
of one UMEM given to a socket of another is a panic at the mistake, not a corrupted frame. The
check is one comparison per burst (the container's tag against the socket's), plus one when a
token is pushed into a container.

### 3c. What the kernel decides is reported, not assumed

`XdpBind` asks for a mode; `rx.zero_copy()` and `tx.zero_copy()` say what was granted.
`needs_kick()` reads the kernel's flag when need-wakeup is on. Without it the flag says nothing,
and the answer is fixed: the transmit half always needs the kick, in copy mode and in zero-copy,
and the receive half never does.

One UMEM can serve several sockets, each on another queue or another interface. The first
`xdp_bind` on a UMEM binds the UMEM's own descriptor; each later one makes a socket that shares
it. The kernel fixes the mode for the UMEM at the first bind, so a later bind that asks for a
different mode or a different need-wakeup is refused as `InvalidInput`.

### 3d. A UMEM over memory you mapped

`xdp_umem` maps the memory itself. A program that already has the memory (a pool on huge pages
it shares with another device, a hugetlbfs file) registers a UMEM over it instead:

```rust,no_run
use worldports::{MapFlags, Prot, XdpUmemConfig, prelude::*};
use worldports_host::Host;

let (os, net) = (Host.os(), Host.net());
// One 2 MiB huge page: 512 chunks of 4096 bytes.
let map = os.mmap_anon(1 << 21, Prot::READ_WRITE, (MapFlags::PRIVATE | MapFlags::POPULATE).huge_shift(21))?;
let cfg = XdpUmemConfig { chunks: 512, ..XdpUmemConfig::default() };
let umem = net.xdp_umem_over(map, 0, &cfg).map_err(|refused| refused.error)?;
# Ok::<(), std::io::Error>(())
```

`xdp_umem_over(map, offset, &cfg)` takes the mapping: the UMEM owns it from then on and unmaps
it when dropped, so the memory cannot go away while the kernel holds its pages. A refusal
hands the mapping back (`HandBackError`), so nothing is lost by trying. The rules:

| Rule | Broken, it answers |
|---|---|
| `offset` is a multiple of the page size (the base page's, also on huge pages) | `EINVAL`, before any call |
| `offset + chunks * chunk_size` is inside the mapping, and `chunks` is not 0 | `EINVAL`, before any call |
| the mapping is readable and writable | `EFAULT` from the kernel, which pins the pages for writing |
| the process has `CAP_NET_RAW` | `EPERM` |

`cfg.pages` is not read: the pages are whatever the mapping has. Bytes of the mapping outside
the range stay mapped and out of reach. An observer sees one call, `net.xdp_umem_over`, with
the mapping's address, the offset and the chunks; a sandbox needs the same raw calls as
`xdp_umem` less the `mmap`. In a forked child the UMEM answers `Forked`, as one `xdp_umem`
made.

**A block shared with other devices.** What the call takes is any `Mapped` value, and it only
keeps it. `Mapped` is an `unsafe` marker: *this value's run stays mapped where it is for as
long as the value lives*. Every part's own mapping has it. A crate that shares one block
between devices gives its own handle the marker (a counted reference to the block, say: a
**share**), passes one share to `xdp_umem_over` and keeps the others, for an RDMA memory
region or a GPU's host registration over the same pages. The UMEM's drop gives up its share and
frees nothing else.

```rust,no_run
use std::{ops::Range, sync::Arc};

use worldports::{Leak, MapFlags, Mapped, Mapping, Prot, XdpUmemConfig, prelude::*};
use worldports_host::{Host, LibcMapping};

/// One share of a block: the block is unmapped when the last share goes.
#[derive(Debug)]
struct Share(Arc<LibcMapping>);
impl Leak for Share {
    fn leak(self) {
        std::mem::forget(self);
    }
}
impl Mapping for Share {
    fn as_ptr(&self) -> *mut u8 {
        self.0.as_ptr()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    unsafe fn zero(&self, range: Range<usize>) {
        // SAFETY: the caller's promise, passed on.
        unsafe { self.0.zero(range) }
    }
}
// SAFETY: a share keeps the block mapped; this program makes no `Os` call on a shared block
// and no reference into it.
unsafe impl Mapped for Share {}

let (os, net) = (Host.os(), Host.net());
let block = Arc::new(os.mmap_anon(1 << 21, Prot::READ_WRITE, MapFlags::PRIVATE)?);
let cfg = XdpUmemConfig { chunks: 512, ..XdpUmemConfig::default() };
let umem = net.xdp_umem_over(Share(Arc::clone(&block)), 0, &cfg).map_err(|refused| refused.error)?;
// `block` is still the program's: register it with the second device from another share.
# drop(umem);
# Ok::<(), std::io::Error>(())
```

Who may touch the pages while the kernel holds them:

| Who | How | Holds |
|---|---|---|
| the program | a chunk's bytes through its `Frame` | the only Rust references to the range there are |
| the program | an `Os` call that unmaps, protects or drops the pages, or a reference made from `as_ptr`, through another share | never: it is what `unsafe impl Mapped` promises for the share type |
| another device | pages registered with it through another share | allowed. What it reads and writes is the promise of that registration's own `unsafe` call, and the program keeps the device's writes out of a chunk while it holds that chunk's frame |
| a second UMEM | the same pages | not refused by the kernel, and wrong: two UMEMs give a frame each to the same bytes. A share type must not allow it |

`unsafe fn xdp_umem_over_raw(memory, &cfg)` is the same registration over memory worldports did
not map, such as a device library's pool. The caller keeps the memory mapped, readable and
writable, until the UMEM is dropped, makes no reference into it but through frames meanwhile,
and registers no other UMEM over it: the kernel accepts a second UMEM over the same
pages without complaint, and two UMEMs would then hand out the same bytes twice.

### 3e. The raw escape

A program with its own table of chunks can skip the tokens. `rx.fill_addrs(&[u64])` and
`tx.transmit_descs(&[XdpDesc])` are `unsafe`: the caller promises the chunks are its own and
that it will not touch them until they come back. `rx.receive_descs` and `tx.complete_addrs`
are safe, as is `umem.as_ptr()`; reading through that pointer is the caller's `unsafe`.

## 4. Usage

A loop that receives frames on queue 0 of an interface, edits each in place and sends it back
out:

```rust,no_run
use worldports::{Frames, Outgoing, Received, XdpBind, XdpUmemConfig, prelude::*};
use worldports_host::Host;

let net = Host.net();
// 4096 chunks of 4096 bytes, mapped and pinned here.
let umem = net.xdp_umem(&XdpUmemConfig::default())?;
// A socket on queue 0: copy mode, need-wakeup on, four rings of 2048 entries.
let (mut rx, mut tx) = net.xdp_bind(&umem, &XdpBind::new(net.if_nametoindex("eth0")?, 0))?;
// A BPF library attaches the XDP program here and puts the socket in its map: `rx` and `tx`
// are both the socket's descriptor.

let mut free = Frames::<64>::new(&umem);
umem.issue(&mut free);                    // 64 tokens, one per chunk
rx.fill(&mut free);                       // the kernel may now receive into them

let mut arrived = Received::<64>::new(&umem);
let mut out = Outgoing::<64>::new(&umem);
loop {
    if rx.needs_kick() {
        net.xdp_kick_rx(&rx)?;
    }
    rx.receive(&mut arrived);             // no call: reads the rx ring
    while out.room() > 0 {
        let Some(mut frame) = arrived.pop() else { break };
        frame.bytes_mut(&umem)[..6].copy_from_slice(&[0xff; 6]);   // a new destination
        let _ = out.push_received(frame); // the same bytes, sent from the same chunk
    }
    tx.transmit(&mut out);                // no call: writes the tx ring
    if tx.needs_kick() {
        net.xdp_kick_tx(&tx)?;            // the one system call of the round
    }
    tx.complete(&mut free);               // chunks whose frames were sent...
    rx.fill(&mut free);                   // ...go back to receive more
}
# Ok::<(), std::io::Error>(())
```

Every chunk in this loop is always in one place: in `free`, on the fill ring, in `arrived`, in
`out`, on the tx ring, or with the kernel. Dropping a token leaks its chunk until the UMEM is
dropped, and the compiler warns of it.

To see drops, read the counters: `net.xdp_statistics(&rx)?`. In copy mode a frame that arrives
when the fill ring is empty, or when the rx ring is full, is dropped silently and counted there
and nowhere else (`rx_dropped` and `rx_fill_ring_empty_descs`, or `rx_ring_full`). In zero-copy
the card itself receives into the chunks, so with an empty fill ring it has nowhere to receive:
the frames are lost at the card, `rx_dropped` stays 0, and the socket counts only the times the
driver came for chunks and found none (`rx_fill_ring_empty_descs`, a few for a burst, not one a
frame). The card's own counters have the frames.

Kick the receive side only when `receive` took nothing. A driver raises the flag at the end of
each pass over the ring, and a kick while frames are waiting is an interrupt that moves nothing.

## 5. Guarantees and limits

- **No call on the data path.** The four bursts touch shared memory only. A burst of 64 costs
  about 0.4 ns a frame over the raw rings, and a receive-and-refill round through the tokens
  about 2 ns a frame, measured against a kernel end in ordinary memory.
- **One owner per chunk,** while the program uses tokens: no two references to a chunk's bytes,
  and none while the kernel holds the chunk. The raw bursts and `Frame::from_raw` are where a
  program takes that on itself.
- **`AF_XDP` needs `CAP_NET_RAW`.** Without it `xdp_umem` is `PermissionDenied`, before any
  memory is mapped. Steering needs more (`CAP_BPF`, `CAP_NET_ADMIN`), in the loader.
- **A queue takes one socket.** A bind to a queue that has one, or had one a few milliseconds
  ago, is `EBUSY`: try again. A UMEM whose first bind was refused binds again with the same ring
  sizes only.
- **The first socket's queue is released with the UMEM.** The UMEM keeps the descriptor its
  first socket is bound on, for the later binds to share, so that queue is free only once the
  UMEM and both halves are dropped.
- **Zero-copy needs a native XDP program.** A zero-copy socket on an interface with no program
  attached binds, and reports zero-copy as granted, and then every transmit kick fails (`EINVAL`
  on an Intel E810, `ENETDOWN` on a ConnectX), while the receive kick answers as if all were
  well. Attach the program before the bind.
- **Without need-wakeup, kick every transmit.** A zero-copy driver that is not kicked sends at
  its next interrupt, which with nothing arriving can be a second away. `tx.needs_kick()` says
  so: it is always true without need-wakeup.
- **A port set down refuses the kicks; a lost carrier does not.** With the socket's own port
  set down, both kicks answer `ENETDOWN`, in copy mode and in zero-copy, and frames queued
  meanwhile go out once it is back. A port that is up and has lost its carrier (the far end
  closed, or the cable pulled) is not seen by the socket: on an E810 and on a ConnectX both kicks
  succeed in both modes and the frames go nowhere. A program that must know watches the link itself
  (`net.link`).
- **A queue's next zero-copy socket can find completions it never sent.** On an E810, a socket
  bound to a queue whose last zero-copy socket closed with frames still in flight starts with
  its completion ring already counting them, with no address written. The host discounts what
  the ring counts before the program could send, so `complete` returns only chunks the socket
  sent.
- **In a forked child** the calls on an inherited UMEM or half answer `Forked`, and the bursts
  move nothing: the rings belong to the parent's socket.
- **Left out:** frames longer than a chunk (multi-buffer), unaligned chunks, transmit metadata
  (checksum and launch-time requests), and per-queue busy-poll settings beyond the socket
  options `Net` already has. A simulated world serves the same calls by running the kernel's
  side of the rings inside the kicks.

### 5a. The cases on a real card

The cases that need a card (zero-copy granted, need-wakeup with a real driver, the trap of a
bind with no program, the kicks with and without busy-poll, a starved socket, a link taken
down) are one test of the workspace's test crate, `the_xdp_cases_pass_over_a_cabled_pair`. It
needs two cabled ports and a way to run a command with each, so it is told both in the
environment, and prints a line and passes when it is not:

| Variable | What it holds |
|---|---|
| `WORLDPORTS_XDP_PAIR_RUN` | A command prefix that runs what follows it with one port, with `CAP_NET_RAW`, `CAP_NET_ADMIN` and `CAP_BPF`, and with `WORLDPORTS_XDP_PAIR_IF` set to the port's interface name. |
| `WORLDPORTS_XDP_PAIR_PEER_RUN` | The same for the port at the other end of the cable. |
| `WORLDPORTS_XDP_PAIR_LINK` | Optional: a file that takes the words `down`, `up`, `peer-down` and `peer-up`, a line each, and sets the first command's port, or its peer, down or up. Without it the link case is not run. |
| `WORLDPORTS_XDP_TIMES` | Optional: when set, the test also times round trips and a one-way stream in each mode, and prints them. Build in release for these. |

The test runs itself once under each command, and the two talk over their standard streams.
Each attaches a small XDP program in native mode, which takes the link down for about a second.

## 6. Checklist

- Is every chunk issued once, and does every token end in a container or a ring, never dropped?
- Do you read `zero_copy()` after the bind, not assume the mode you asked for?
- Do you kick only when `needs_kick()` says so, the receive side only when nothing arrived, and
  treat `Ok(None)` from a kick as "take the completions and kick again"?
- Is the XDP program attached before a zero-copy bind?
- Does the fill ring always hold chunks? An empty fill ring drops frames without an error.
- Do you watch `xdp_statistics`? It is the only place a drop shows.
- Are there at least as many chunks as fill-ring entries plus tx-ring entries plus what the
  program holds at its busiest?

## 7. Further reading

- Kernel docs: [AF_XDP](https://docs.kernel.org/networking/af_xdp.html).
- Header: `linux/if_xdp.h` (the socket options, `struct xdp_desc`, the ring offsets).
- The conformance cases `xdp_round_trip`, `xdp_drop_counted`, `xdp_shared_umem`, `xdp_link_down`
  and `xdp_fill_ring_full` ([17 Conformance](17-conformance.md)) run over a link the caller
  gives, and show a complete program, steering included, in the repository's tests.
