# Networking and device facts: sockets that never block, and a NIC read once

This chapter covers the `Net` part: TCP, UDP and Unix sockets whose plain calls never wait, the
metadata a datagram carries beside its bytes (its congestion mark, its size on the wire, its
timestamps), sending and receiving many messages in one call, the socket's error queue, name
lookups with a deadline, and the facts of a network card read at startup. Waiting on many sockets
at once is the job of the two drivers on `Os`: `poll` and the readiness poller (chapter
[02](02-waiting.md), section 4) and the completion ring ([06](06-ring.md)). This chapter is about
the socket itself.

-----

## 1. The problem

A feed handler reads an SPX options quote stream from one socket and, between messages, sends
orders on another. Three failures are common in code like this, and each comes from the network
calls themselves.

- **A blocking call on a socket the program did not make.** A vendor library hands over its
  socket, already blocking. The handler calls `recv` on it "just to drain it", finds nothing, and
  the whole thread sleeps until the venue speaks again, while orders queue behind it.
- **Two spellings of "nothing yet".** One backend answers `Err(WouldBlock)`, another `Ok(0)`.
  A wrapper written against the first reads a quiet connection on the second as a closed one, and
  hangs up a healthy feed.
- **A name lookup with no deadline.** `getaddrinfo(3)` takes no timeout. Against a DNS server that
  does not answer, it waits for as long as the system's resolver settings say, often many
  seconds, and nothing can interrupt it.

And a fourth, about device facts: a handler that asks the kernel for a card's queue counts on
every message takes a kernel-wide lock (the network-configuration lock, RTNL) that a slow driver
can hold for a long time, so the fast path inherits the slow driver's pauses.

-----

## 2. The idea

### 2a. Terms

- A **socket** is a kernel endpoint for network traffic, named by a descriptor. A **stream**
  socket (TCP, a Unix stream) carries an ordered byte stream; a **datagram** socket (UDP) carries
  separate messages.
- A socket is **blocking** when a call with nothing to do waits; **non-blocking** when it answers
  `EAGAIN` at once instead. The mode is a flag on the open socket (`O_NONBLOCK`), shared by every
  holder of it. A per-call flag, `MSG_DONTWAIT`, makes one call non-blocking whatever the socket's
  mode.
- **Readiness** is the kernel's answer to "would a call on this socket do something now?":
  readable, writable, or in error.

### 2b. One spelling of "nothing yet"

worldports' waiting rule, in full in [02](02-waiting.md): a plain call never waits, and "nothing
yet" is `Ok(None)`. Each call that can have nothing yet has a `_by(.., deadline)` form that waits
until it has something or the deadline passes, and answers `Ok(None)` at the deadline.

```text
   net.recv(&s, buf)                      net.recv_by(&s, buf, deadline)
         │                                         │
   bytes queued? ──yes──► Ok(Some(n))        ┌─► net.recv(&s, buf) ── Some ──► Ok(Some(n))
         │                                   │          │ None
         no                                  │   now >= deadline? ── yes ──► Ok(None)
         │                                   │          │ no
         ▼                                   │   poll_by(&s, READABLE, deadline)
     Ok(None)                                │          │ readable          │ the deadline,
   (never WouldBlock,                        └──────────┘                   │ nothing ready
    never Ok(0))                                                            ▼
                                                          the last look: net.recv(&s, buf)
                                                            Some ──► Ok(Some(n))
                                                            None ──► Ok(None)
                     Ok(Some(0)) into a non-empty buffer: the peer closed the stream
```

The `_by` forms are built from the plain call and `poll_by` in the trait itself, so any world that
answers the plain calls gets them; `Host` makes each the same way, as one call of its own. Every look is the plain call, so
no pass can block. When `poll_by` reaches the deadline with nothing ready, they take one last
look, the plain call, so a datagram that arrived as the wait timed out is answered rather than
left behind. `tcp_connect_by` has no plain call, and its last look is a zero-wait `poll` for
writable. `Host`'s waits on its own descriptors do the same (chapter [02](02-waiting.md),
section 3b). The deadline is a `Timestamp` on the world's clock, so in a simulated world a test
can move time past it without waiting.

### 2c. What travels beside a datagram

A UDP datagram can carry, beside its bytes, information the kernel reads or writes in **control
messages** (`cmsg`, see [`cmsg(3)`](https://man7.org/linux/man-pages/man3/cmsg.3.html)):

- **ECN**, Explicit Congestion Notification: two bits in the IP header. A sender marks a packet
  "ECN-capable"; a congested router then marks it "congestion experienced" instead of dropping
  it, and the receiver reports the mark back. QUIC uses it.
- **GSO**, Generic Segmentation Offload: the sender hands the kernel one large buffer and a
  segment size, and the kernel (or the card) cuts it into datagrams. One system call sends many
  datagrams.
- **GRO**, Generic Receive Offload: the reverse. Several datagrams of one size arrive as one
  buffer, with their size (the **stride**) beside it.
- **Timestamps.** A **software stamp** is the kernel's wall-clock reading when the packet passed
  through it. A **hardware stamp** is the card's own clock, a **PHC** (PTP Hardware Clock), read
  as the packet crossed the wire. A receive stamp comes with the datagram; a transmit stamp is
  posted later, on the socket's error queue.
- The **error queue** is a second queue on each socket where the kernel posts what it learns
  after a send: transmit timestamps, and errors such as an ICMP "port unreachable". It is read
  with `recvmsg(MSG_ERRQUEUE)`, and a pending entry makes the socket report **error** readiness.

```text
  send_msg(&s, &SendMsg { bytes, meta })              recv_msg(&s, &mut RecvMsg { buf, meta })
  ┌──────────────────────────────┐                    ┌───────────────────────────────────────┐
  │ bytes: "SPX 5912.25"         │   ── the wire ──►  │ buf[..meta.len]: "SPX 5912.25"        │
  │ meta.to:  127.0.0.1:41000    │                    │ meta.from: the sender                 │
  │ meta.src: 127.0.0.1          │                    │ meta.dst:  127.0.0.1 (PktInfo)        │
  │ meta.ecn: Ect0               │                    │ meta.ecn:  Ect0      (RecvTos)        │
  │ meta.segment: Some(1000)     │                    │ meta.stride: Some(1000) (UdpGro)      │
  └──────────────────────────────┘                    │ meta.software_stamp: WallTime         │
        │                                             │ meta.hardware_stamp: PhcTime (*)      │
        └── later, on the sender's error queue:       │ meta.truncated: the buffer was short  │
            recv_errqueue(&s) ─► TxReport::Stamp(TxStamp { id, software, hardware })
                                 or TxReport::ZeroCopyDone { sends, copied }

   (*) PhcTime: a reading of the card's own clock, seconds and nanoseconds. It is neither a
       WallTime nor a Timestamp: the card's clock is a third clock (`phc_offset`, section 3f).
```

### 2d. Facts at startup, values on the hot path

A card's link state, driver, queue counts, timestamp abilities, RDMA ports and data-centre
bridging settings are read through netlink and `ioctl` requests, several of which take RTNL. They
change rarely. So a program reads them once, at startup, into a plain value, and its hot path
reads the value.

```text
  startup (may take locks, may wait)            hot path (no system call)
  ──────────────────────────────────            ─────────────────────────
  net.rtnl_getlink("eth0")      ─┐
  net.ethtool_ts_info("eth0")    ├──► LinkFacts { mtu, up, stamps, phc, .. } ──► read on every message
  net.dcb_get("eth0")            │
  net.phc_open("eth0")          ─┘
```

-----

## 3. How worldports does it

### 3a. Sockets, and calls that never wait

[`Net`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html) is reached as `w.net()`. Its
sockets are associated types (`TcpStream`, `UdpSocket`, `UnixStream`, `UnixSeqpacket`, and a
listener for each stream kind), each an inert handle: `send`, `recv` and every other call are
part methods taking `&impl AsSocket<Self>`, so one method serves every family, and a file passed
where a socket is wanted is a compile error. A socket closes when it is dropped.

Every call that can have nothing yet answers `Ok(None)` for it:
[`recv`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.recv),
[`send`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.send) (a full send
buffer), [`tcp_accept`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.tcp_accept)
(no connection queued), and the rest. Each has its
[`_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.recv_by) form. Two calls
are nothing but a wait, so they exist only as `_by`:
[`tcp_connect_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.tcp_connect_by)
and [`resolve_by`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.resolve_by).
`send_by` answers the count it sent, which may be short; there is no "send everything" form,
because one that stopped at its deadline mid-buffer would lose the count, and a stream cannot be
resumed without it.

**How `Host` keeps the promise.** `Host`'s network,
[`LibcNet`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcNet.html), makes every
socket `SOCK_NONBLOCK | SOCK_CLOEXEC`, passes `MSG_DONTWAIT` on every byte call and `MSG_NOSIGNAL`
on every send, and turns the kernel's `EAGAIN` into `Ok(None)`. *What goes wrong without the
per-call flag:* a descriptor the program did not make (a vendor library's socket, borrowed as a
[`LibraryFd`](https://docs.rs/worldports/0.3.0/worldports/struct.LibraryFd.html)) may be
blocking, and a plain `recv` on it would sleep. *What goes wrong without `MSG_NOSIGNAL`:* a send
to a closed peer raises `SIGPIPE`, which ends the process; with it, the send answers
`BrokenPipe`.

```rust
use std::os::{fd::AsRawFd, unix::net::UnixDatagram};

use worldports::{LibraryFd, prelude::*};
use worldports_host::Host;

let (ours, _theirs) = UnixDatagram::pair()?;
ours.set_nonblocking(false)?; // a library's socket, blocking
// SAFETY: `ours` stays open while `library` lives.
let library = unsafe { LibraryFd::borrow_raw(ours.as_raw_fd()) };
let mut buf = [0u8; 64];
assert_eq!(Host.net().recv(&library, &mut buf)?, None); // at once: MSG_DONTWAIT
# Ok::<(), std::io::Error>(())
```

Notice that the socket's own mode did not change: only this call was told not to wait.

Two kinds of descriptor cannot be protected by a per-call flag, because their calls take none: a
listening socket (`accept4` has no no-wait flag) and an eventfd (its `write`). So a world's
listeners stay non-blocking, and
[`Os::fcntl_setfl`](https://docs.rs/worldports/0.3.0/worldports/trait.Os.html#method.fcntl_setfl)
refuses to make one blocking with `InvalidInput`. [02](02-waiting.md) tells that story.

### 3b. Messages and their metadata

[`send_msg`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.send_msg) takes a
[`SendMsg`](https://docs.rs/worldports/0.3.0/worldports/struct.SendMsg.html): the bytes, and a
[`SendMeta`](https://docs.rs/worldports/0.3.0/worldports/struct.SendMeta.html) with the
destination, the source address, the [`Ecn`](https://docs.rs/worldports/0.3.0/worldports/enum.Ecn.html)
mark and the GSO segment size.
[`recv_msg`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.recv_msg) fills a
[`RecvMsg`](https://docs.rs/worldports/0.3.0/worldports/struct.RecvMsg.html): the buffer, and a
[`RecvMeta`](https://docs.rs/worldports/0.3.0/worldports/struct.RecvMeta.html) with the sender,
the address it was sent to, the ECN mark, the GRO stride, whether the datagram was cut short, and
the two receive stamps.

The receiver asks for what it wants when it makes the socket, with
[`SockOpt`](https://docs.rs/worldports/0.3.0/worldports/enum.SockOpt.html) values applied before
the bind: `PktInfo(true)` for the destination address, `RecvTos(true)` for the ECN mark,
`UdpGro(true)` for coalescing, and `Timestamping(flags)` for the stamps. The same enum carries
the options a stream needs: `ReusePort(true)` lets several sockets bind one port, the kernel
spreading connections between them; `KeepAlive(Some(idle))` probes a quiet TCP connection after
`idle`; and `TcpUserTimeout(d)` drops a connection whose sent data has gone unacknowledged for
`d`, so a dead peer is noticed within a bound.
[`TimestampFlags`](https://docs.rs/worldports/0.3.0/worldports/struct.TimestampFlags.html) says
which: `RX_SOFTWARE | SOFTWARE` for the kernel's receive stamp, `TX_SOFTWARE` for a transmit stamp,
`RX_HARDWARE | RAW_HARDWARE` for the card's, and `OPT_ID` to number each send so a stamp names the
send it is for. `SockOpt` is one typed enum, so a wrong-sized option value cannot be written.

Three options are for a receiver that polls its card's queue itself instead of sleeping until
the card's interrupt (*busy polling*): `BusyPoll(d)` is how long a receive with nothing queued
polls, `PreferBusyPoll(true)` asks the kernel to leave the queue's interrupt off while the
program keeps polling, and `BusyPollBudget(n)` is the most packets one poll takes. Measured on
Linux 7.0 with no capability: any process may set `BusyPoll` to any time, turn the preference
off and set a budget of 0; turning the preference on and raising the budget are `EPERM` without
`CAP_NET_ADMIN`; and the kernel reads back the time and the preference but has no read of the
budget. The conformance case `busy_poll_options` holds a world to that.

**A kernel software stamp is a `WallTime`, never a `Timestamp`.** The kernel reads it from the
wall clock, which NTP or an administrator can step. A `Timestamp` is the step-free clock that
deadlines use ([03](03-time.md)). *What goes wrong if they were one type:* a feed handler that
measured a quote's age as `clock.now() - stamp` would be off by every clock step since the
process started. With two types the subtraction does not compile, and the handler compares the
stamp with `os.clock_gettime(WallClockId::Realtime)`, another wall-clock reading.

### 3c. Batches

[`send_batch`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.send_batch) and
[`recv_batch`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.recv_batch) are
`sendmmsg(2)` and `recvmmsg(2)`: many messages, one system call. Each answers the count of
messages moved, and each received message's length is in its `meta.len`. A batch and GSO are
two ways to the same saving: the batch moves several messages of any sizes, GSO moves one buffer
cut into equal datagrams. On the ring, the batch is many operations per submit ([06](06-ring.md)).

### 3d. The error queue

[`recv_errqueue`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.recv_errqueue)
takes the next report of the sender's error queue, a `TxReport`, or `Ok(None)` when there is
none. A report is one of two kinds:

- `TxReport::Stamp`, a transmit stamp ([`TxStamp`](https://docs.rs/worldports/0.3.0/worldports/struct.TxStamp.html)),
  with `SockOpt::Timestamping` on;
- `TxReport::ZeroCopyDone { sends, copied }`, with `SockOpt::ZeroCopy` on: the sends made with
  `SendFlags::ZEROCOPY` (in `SendMeta::flags`) numbered `sends.first` to `sends.last` are done,
  and the kernel holds their pages no more. The numbers count each message the kernel took and
  wrap at `u32::MAX`, so ask `sends.covers(n)` rather than compare. Without `SockOpt::ZeroCopy`
  the kernel ignores the flag, copies, and never reports. A zero-copy send hands the kernel the caller's pages instead of copying
  them, so bytes written there before this report may be the ones sent. `copied` says the
  kernel copied after all, as it does on the loopback and on a card that cannot send from the
  pages, where zero-copy saves nothing.

Its `_by` form waits on error readiness, which a pending report raises. Two edge cases are
decided:

- An entry that is neither (an ICMP error, with `IP_RECVERR` on) answers its error, such as
  `ConnectionRefused`.
- With the queue empty, a pending socket error (a connected UDP socket whose peer refused) answers
  that error and clears it, as `SO_ERROR` does. *What goes wrong without it:* the pending error
  keeps the socket ready, so `recv_errqueue_by` would loop, finding no stamp each time, until its
  deadline. The test that pins this sends to a closed port and sees the refusal once, then
  `Ok(None)` at the deadline.

### 3e. Names with a deadline: `resolve_by`

[`resolve_by(host, port, deadline)`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.resolve_by)
answers the host's addresses in the resolver's order, `Ok(None)` at the deadline, and `NotFound`
for a name that does not exist.

It is hard to build on glibc, for three reasons. `getaddrinfo(3)` takes no timeout. The
asynchronous form, `getaddrinfo_a(3)`, runs the lookup on glibc's own thread, and
`gai_cancel(3)` can remove it only if that thread has not started it. And a started lookup keeps
writing its result into the request's memory after the caller has given up, so the caller cannot
free that memory when it returns.

```text
 caller's thread                                   glibc's resolver thread
 ───────────────                                   ───────────────────────
 resolve_by("venue.example", 443, deadline)
   getaddrinfo_a(GAI_NOWAIT) ─────────────────────► the lookup is queued, then started
   gai_suspend(the time left) ...                    asking a DNS server that does not answer
   the deadline passes: gai_cancel
     "cancelled"   ─► free the request now
     "running"     ─► put the request on the let-go list ─┐
   answer Ok(None)                                         │   ... later the lookup ends and
                                                           └── writes its result into the request
 a later resolve_by, or net.stats(): free every listed request glibc reports done
```

`Host` holds each lookup in one heap block that glibc alone writes while the lookup runs, frees it
only once glibc's own status says it is done, and counts the abandoned lookups still running in
[`NetStats::resolve_leaks`](https://docs.rs/worldports/0.3.0/worldports/struct.NetStats.html).
One more trap remains: glibc's resolver lock has no fork handler, so a child forked while another
thread held it would wait for ever in its first lookup. In a child forked (without `exec`) from a
process that has started a lookup, `resolve_by` answers `Forked` at once; a child of a process
that never resolved looks names up normally. [16](16-fork.md) covers fork.

### 3f. Interface and device facts

Each read of an interface takes its name (`xdp_features` its index), and an interface the caller's **network namespace** (the
kernel's separate set of interfaces, addresses and routes that a process sees; a container usually
has its own) cannot see
answers `NotFound` in every world (`Host` translates the kernel's `ENODEV`). None sets anything,
and one needs a privilege: `devlink_eswitch_mode` is `PermissionDenied` without `CAP_NET_ADMIN`.

| Call | Kernel request | Answers |
|---|---|---|
| [`interfaces()`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.interfaces), `if_nametoindex(name)` | `getifaddrs(3)`, `if_nametoindex(3)` | every interface and its addresses; an index for `SockOpt::MulticastJoin` |
| [`rtnl_getlink(name)`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.rtnl_getlink) | `RTM_GETLINK` | [`Link`](https://docs.rs/worldports/0.3.0/worldports/struct.Link.html): MTU, state, carrier, queue counts, speed |
| `ethtool_drvinfo`, `ethtool_channels`, `ethtool_ring_sizes` | `ETHTOOL_G*` | the driver and firmware; queue counts; ring sizes |
| [`ethtool_ts_info(name)`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.ethtool_ts_info) | `ETHTOOL_GET_TS_INFO` | which stamps the card makes, and its PHC's index |
| [`rdma_sys_get()`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.rdma_sys_get), `rdma_dev_get(dev)` | `RDMA_NLDEV_CMD_*` | the RDMA core's settings; a device and its ports, with each port's network device |
| [`dcb_get(name)`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.dcb_get) | `RTM_GETDCB` | data-centre bridging: PFC (priority flow control: which traffic priorities pause rather than drop, which lossless RoCE needs), ETS (enhanced transmission selection: each priority group's share of the link's bandwidth), the priority table |
| [`phc_open(name)`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html#method.phc_open), `phc_gettime`, `phc_offset` | `/dev/ptpN`, read only | the card's clock, and its offset from the wall clock (the narrowest of up to 25 samples) |
| `xdp_features(ifindex)`, `ethtool_rings(name)`, `ethtool_features(name)` | `NETDEV_CMD_DEV_GET`, `ETHTOOL_MSG_RINGS_GET`, `ETHTOOL_MSG_FEATURES_GET` | what `AF_XDP` can use on the card; its ring sizes and header split; its offloads |
| `devlink_ports()`, `devlink_info(handle)`, `devlink_eswitch_mode(handle)` | `DEVLINK_CMD_*_GET` | the card's ports and what each stands for; its firmware versions; its e-switch's mode |

A card's clock is read and never set. *Why the DCB and RDMA reads exist at all:* **RoCE** (RDMA
over Converged Ethernet) carries RDMA traffic over ordinary Ethernet, and it works well only on a
*lossless* network, where a congested switch pauses a sender rather than drop its packets. So a
layer that runs RoCE must refuse a port without PFC, and those facts have no file in `/sys`, only
netlink.

-----

## 4. Usage

**A TCP round trip on the loopback.** Listen, connect, accept and exchange a quote, each wait
bounded by one deadline.

```rust
use std::time::Duration;

use worldports::{NetAddr, prelude::*};
use worldports_host::Host;

let net = Host.net();
let deadline = Host.clock().now() + Duration::from_secs(5);
let listener = net.tcp_listen("127.0.0.1:0".parse().expect("an address"), 16, &[])?; // 16: the backlog of unaccepted connections
let NetAddr::Ip(addr) = net.local_addr(&listener)? else { unreachable!("a TCP listener has an IP address") };

assert!(net.tcp_accept(&listener)?.is_none()); // nobody yet: None, at once
let desk = net.tcp_connect_by(addr, &[], deadline)?.expect("connected in time");
let (venue, _peer) = net.tcp_accept_by(&listener, deadline)?.expect("accepted in time");

net.send_by(&desk, b"SPXW 6000C 12.40", deadline)?;
let mut buf = [0u8; 32];
let n = net.recv_by(&venue, &mut buf, deadline)?.expect("arrived in time");
assert_eq!(&buf[..n], b"SPXW 6000C 12.40");
assert_eq!(net.recv(&venue, &mut buf)?, None); // nothing yet

drop(desk); // the desk hangs up
assert_eq!(net.recv_by(&venue, &mut buf, deadline)?, Some(0)); // the stream's end
# Ok::<(), std::io::Error>(())
```

Notice the three answers of a receive, each with one meaning: `Some(n)` bytes, `None` nothing
yet, `Some(0)` the peer closed.

**A datagram's metadata, and its transmit stamp.** A sender marks a quote ECN-capable and asks
for a transmit stamp; the receiver reads the sender, the destination, the mark and the kernel's
receive stamp. Two names in it: `OPT_TSONLY` asks the error queue to carry the stamp alone, not a
copy of the packet; and [`NetAddr`](https://docs.rs/worldports/0.3.0/worldports/enum.NetAddr.html)
is a socket's address of any family (`Ip`, `Unix` for a path, `UnixAbstract`, `Unnamed`), which
the closure `ip` unwraps to its IP form.

```rust
use std::{net::{IpAddr, Ipv4Addr, SocketAddr}, time::Duration};

use worldports::{Ecn, NetAddr, RecvMsg, SendMeta, SendMsg, SockOpt, TimestampFlags, TxReport, prelude::*};
use worldports_host::Host;

let ip = |a: NetAddr| match a { NetAddr::Ip(a) => a, other => panic!("{other:?}") };
let net = Host.net();
let deadline = Host.clock().now() + Duration::from_secs(5);
let any: SocketAddr = "127.0.0.1:0".parse().expect("an address");

let rx = net.udp_bind(any, &[
    SockOpt::PktInfo(true),
    SockOpt::RecvTos(true),
    SockOpt::Timestamping(TimestampFlags::RX_SOFTWARE | TimestampFlags::SOFTWARE),
])?;
let stamps = TimestampFlags::TX_SOFTWARE | TimestampFlags::SOFTWARE | TimestampFlags::OPT_ID | TimestampFlags::OPT_TSONLY;
let tx = net.udp_bind(any, &[SockOpt::Timestamping(stamps)])?;
let (to, from) = (ip(net.local_addr(&rx)?), ip(net.local_addr(&tx)?));

let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
let meta = SendMeta { to: Some(to), src: Some(loopback), ecn: Ecn::Ect0, ..SendMeta::default() };
assert_eq!(net.send_msg(&tx, &SendMsg { bytes: b"SPX 5912.25", meta })?, Some(11));

let mut buf = [0u8; 64];
let mut m = RecvMsg::new(&mut buf);
assert_eq!(net.recv_msg_by(&rx, &mut m, deadline)?, Some(11));
assert_eq!((m.meta.from, m.meta.dst, m.meta.ecn), (Some(from), Some(loopback), Ecn::Ect0));
assert!(m.meta.software_stamp.is_some() && !m.meta.truncated);

let Some(TxReport::Stamp(sent)) = net.recv_errqueue_by(&tx, deadline)? else { panic!("a stamp in time") };
assert_eq!(sent.id, Some(0)); // the first send on this socket
assert!(sent.software.is_some());
# Ok::<(), std::io::Error>(())
```

Notice that the transmit stamp arrives on the sender's error queue, numbered by `OPT_ID`, so an
order gateway can match each stamp to the send it measured.

**A batch, and one buffer cut into datagrams.** Three quotes in one `sendmmsg`, then 3,000 bytes
sent as three 1,000-byte datagrams by GSO, each read back with one `recvmmsg`.

```rust
use std::{net::SocketAddr, time::Duration};

use worldports::{NetAddr, RecvMsg, SendMeta, SendMsg, prelude::*};
use worldports_host::Host;

let ip = |a: NetAddr| match a { NetAddr::Ip(a) => a, other => panic!("{other:?}") };
let net = Host.net();
let deadline = Host.clock().now() + Duration::from_secs(5);
let any: SocketAddr = "127.0.0.1:0".parse().expect("an address");
let (rx, tx) = (net.udp_bind(any, &[])?, net.udp_bind(any, &[])?);
let meta = SendMeta { to: Some(ip(net.local_addr(&rx)?)), ..SendMeta::default() };

let quotes = [b"bid".as_slice(), b"ask", b"last"].map(|bytes| SendMsg { bytes, meta });
assert_eq!(net.send_batch(&tx, &quotes)?, Some(3)); // three datagrams, one system call

let gso = SendMsg { bytes: &[7; 3000], meta: SendMeta { segment: Some(1000), ..meta } };
assert_eq!(net.send_msg(&tx, &gso)?, Some(3000)); // one buffer, cut by the kernel

let mut lens = Vec::new();
while lens.len() < 6 {
    let mut bufs = [[0u8; 2048]; 4];
    let mut msgs: Vec<RecvMsg<'_>> = bufs.iter_mut().map(|b| RecvMsg::new(b)).collect();
    let n = net.recv_batch_by(&rx, &mut msgs, deadline)?.expect("arrived in time");
    lens.extend(msgs[..n].iter().map(|m| m.meta.len));
}
assert_eq!(lens, [3, 3, 4, 1000, 1000, 1000]);
# Ok::<(), std::io::Error>(())
```

Notice that the receiver sees GSO's output as ordinary datagrams: segmentation is the sender's
saving, invisible on the wire.

**Names and facts at startup.** A lookup with a deadline, then the facts of one interface read
into a plain value the hot path keeps. The loopback stands in for a card here, so the example runs
on any machine.

```rust
use std::{io, time::Duration};

use worldports::{OperState, TimestampFlags, World, prelude::*};
use worldports_host::Host;

/// One network port's facts, read once at startup.
#[derive(Debug)]
struct LinkFacts {
    mtu: u32,
    up: bool,
    software_stamps: bool,
    phc: Option<u32>,
}

fn read_link<W: World>(w: &W, ifname: &str) -> io::Result<LinkFacts> {
    let link = w.net().rtnl_getlink(ifname)?;
    let ts = w.net().ethtool_ts_info(ifname)?;
    Ok(LinkFacts {
        mtu: link.mtu,
        up: matches!(link.oper_state, OperState::Up | OperState::Unknown), // the loopback says Unknown
        software_stamps: ts.so_timestamping.contains(TimestampFlags::RX_SOFTWARE),
        phc: ts.phc_index,
    })
}

let soon = Host.clock().now() + Duration::from_secs(5);
let found = Host.net().resolve_by("localhost", 5912, soon)?.expect("in time");
assert!(found.contains(&"127.0.0.1:5912".parse().expect("an address")));
assert_eq!(Host.net().resolve_by("localhost", 5912, Host.clock().now())?, None); // already passed

let lo = read_link(&Host, "lo")?;
assert!(lo.up && lo.mtu >= 1500 && lo.software_stamps);
assert_eq!(lo.phc, None); // the loopback has no hardware clock
assert_eq!(Host.net().phc_open("lo").unwrap_err().kind(), io::ErrorKind::NotFound);
assert_eq!(read_link(&Host, "no-such0").unwrap_err().kind(), io::ErrorKind::NotFound);
# Ok::<(), io::Error>(())
```

Notice that a lookup whose deadline has already passed answers `None` without waiting, and that
"no such interface" and "no clock" are both `NotFound`, which a layer reports as "not observable
here" rather than as a mismatch.

-----

## 5. Guarantees and limits

**worldports promises:**

- No `Net` call answers `WouldBlock`, and none answers `Ok(0)` for "nothing yet". `Ok(Some(0))`
  from a stream's `recv` is the peer's close (or an empty buffer).
- On `Host`, a plain byte call never waits, even on a blocking descriptor it borrowed, and a send
  to a closed peer answers `BrokenPipe`, never `SIGPIPE`.
- Every `_by` form reads its deadline on the world's clock on each pass, so a socket that stays
  ready while its call finds nothing (a pending error) does not hold the call past its deadline.
- `resolve_by` answers by its deadline, never frees a lookup glibc may still write, and answers
  `Forked` in a child where glibc's lock may be held.
- An interface the namespace cannot see is `NotFound` in every world.

**It does not promise:**

- That a deadline is exact: `Host`'s waits sleep in the kernel for the time left, and the thread
  may be scheduled late.
- That an abandoned lookup's memory is freed at once: it is freed by a later call once glibc is
  done. One glibc never started stays counted in `resolve_leaks`.
- A software stamp's relation to the deadline clock: it is a wall-clock reading.
- That a fact stays true: a link can go down after startup. A program that must notice reads the
  fact again off the hot path, or watches the socket's errors.
- That `ethtool_*` and `rtnl_getlink` are quick: they take RTNL. Where a program only needs queue
  counts, `/sys/class/net/<if>/queues/` read through `Fs` takes no lock.

-----

## 6. Checklist

- Every receive distinguishes `Some(n)`, `None` (nothing yet) and `Some(0)` (closed).
- Every wait is a `_by` form with a deadline on the world's clock, or a driver's wait
  ([02](02-waiting.md), [06](06-ring.md)).
- A vendor library's socket is borrowed as a `LibraryFd` and used through `w.net()`, never
  with a raw `recv`.
- Socket options are set at creation (`opts: &[SockOpt]`), before the bind, where buffer sizes
  and `ReusePort` must be.
- Wire timestamps are compared with wall-clock readings, never with `Timestamp`s.
- A long-lived connection sets `TcpUserTimeout` or the keepalives, so a dead peer is noticed
  within a bound.
- Name lookups use `resolve_by` with a deadline, off the hot path.
- Card facts are read once at startup into a value; the hot path makes no fact call.

-----

## 7. Further reading

- docs.rs: [`Net`](https://docs.rs/worldports/0.3.0/worldports/trait.Net.html),
  [`SockOpt`](https://docs.rs/worldports/0.3.0/worldports/enum.SockOpt.html),
  [`SendMeta`](https://docs.rs/worldports/0.3.0/worldports/struct.SendMeta.html),
  [`RecvMeta`](https://docs.rs/worldports/0.3.0/worldports/struct.RecvMeta.html),
  [`TxStamp`](https://docs.rs/worldports/0.3.0/worldports/struct.TxStamp.html),
  [`NetStats`](https://docs.rs/worldports/0.3.0/worldports/struct.NetStats.html),
  [`LibraryFd`](https://docs.rs/worldports/0.3.0/worldports/struct.LibraryFd.html),
  [`LibcNet`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.LibcNet.html).
- In this guide: [02 The waiting rule](02-waiting.md) for the waiting rule, `poll` and the poller
  (section 4);
  [03 Time](03-time.md) for `Timestamp` against `WallTime`; [06 The ring](06-ring.md) for
  sockets on `io_uring`; [16 Fork](16-fork.md); [08 Heterogeneous hosts](08-heterogeneous.md) for
  RDMA and device descriptors.
- Man pages: [`socket(7)`](https://man7.org/linux/man-pages/man7/socket.7.html),
  [`send(2)`](https://man7.org/linux/man-pages/man2/send.2.html) (`MSG_DONTWAIT`, `MSG_NOSIGNAL`),
  [`recvmmsg(2)`](https://man7.org/linux/man-pages/man2/recvmmsg.2.html),
  [`sendmmsg(2)`](https://man7.org/linux/man-pages/man2/sendmmsg.2.html),
  [`udp(7)`](https://man7.org/linux/man-pages/man7/udp.7.html) (`UDP_SEGMENT`, `UDP_GRO`),
  [`getaddrinfo_a(3)`](https://man7.org/linux/man-pages/man3/getaddrinfo_a.3.html).
- Kernel docs: [timestamping](https://docs.kernel.org/networking/timestamping.html),
  [segmentation offloads](https://docs.kernel.org/networking/segmentation-offloads.html),
  [PTP hardware clocks](https://docs.kernel.org/driver-api/ptp.html).
