//! The network's cases: a refused connect, the accept shape, an orderly close, an empty receive,
//! a loopback stream, a full backlog, a cut datagram, and a cut `recv_fds`.

use core::time::Duration;
use std::{
    format, io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    path::PathBuf,
    vec,
    vec::Vec,
};

use thiserror::Error;

use super::{
    Breach,
    case::{Case, LATE, SOON, WAIT},
};
use crate::{AsSocket, Clock, Env, FdsTruncated, Fs, Interest, MemfdFlags, Net, NetAddr, Os, Random, ReceivedFdOf, RecvMsg, Shutdown, Threads, World};

/// Returns the loopback address with any port.
pub(super) const fn loopback() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
}

/// Returns a path for a Unix socket, under the world's temporary directory, that no other case
/// uses.
pub(super) fn socket_path<W: World, C: Clock>(w: &W, case: &Case<C>) -> Result<PathBuf, Breach> {
    let n = case.setup("random.next_u64", w.random().next_u64())?;
    Ok(w.env().temp_dir().join(format!("worldports-conformance-{n:016x}.sock")))
}

/// Returns the IP address of `s`, a socket bound to one.
pub(super) fn ip_of<N: Net, C: Clock>(net: &N, case: &Case<C>, s: &(impl AsSocket<N> + ?Sized)) -> Result<SocketAddr, Breach> {
    match case.setup("net.local_addr", net.local_addr(s))? {
        NetAddr::Ip(a) => Ok(a),
        other => Err(case.breach("net.local_addr", format!("answered {other:?} for a socket bound to an IP address"))),
    }
}

/// Checks a connect to a port nobody listens on.
///
/// `tcp_connect_start` answers a stream at once, which becomes writable, and whose `take_error`
/// answers `ConnectionRefused`; `tcp_connect_by` answers `Err(ConnectionRefused)`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn connect_refused<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("connect_refused", w.clock()), w.net());
    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 1, &[]))?;
    let at = ip_of(net, &case, &l)?;
    drop(l);
    let started = case.at_once("net.tcp_connect_start", || net.tcp_connect_start(at, &[]))?;
    let started = case
        .served("net.tcp_connect_start", started)?
        .map_err(|e| case.breach("net.tcp_connect_start", format!("answered {e} for a closed port, where the start succeeds and the refusal comes later")))?;
    let ready = case.served("net.poll_by", net.poll_by(&started, Interest::WRITABLE, case.after(SOON)))?;
    case.ensure(matches!(ready, Ok(Some(_))), "net.poll_by", || format!("answered {ready:?}, where a refused connect becomes writable"))?;
    let error = case.served("net.take_error", net.take_error(&started))?;
    let refused = matches!(&error, Ok(Some(e)) if e.kind() == io::ErrorKind::ConnectionRefused);
    case.ensure(refused, "net.take_error", || format!("answered {error:?}, not `ConnectionRefused`"))?;
    let direct = case
        .served("net.tcp_connect_by", net.tcp_connect_by(at, &[], case.after(SOON)))?
        .map(|s| s.is_some())
        .map_err(|e| e.kind());
    case.ensure(direct == Err(io::ErrorKind::ConnectionRefused), "net.tcp_connect_by", || {
        format!("answered {direct:?}, not `Err(ConnectionRefused)`")
    })
}

/// Checks that each accept answers the stream and a `NetAddr` equal to the connector's
/// `local_addr`: TCP, Unix stream and Unix sequenced-packet.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn accept_shape<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("accept_shape", w.clock()), w.net());
    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 4, &[]))?;
    let at = ip_of(net, &case, &l)?;
    let c = case.setup("net.tcp_connect_by", net.tcp_connect_by(at, &[], case.after(SOON)))?;
    let c = c.ok_or_else(|| case.breach("net.tcp_connect_by", "answered `None` for a listening loopback port"))?;
    let accepted = case.setup("net.tcp_accept_by", net.tcp_accept_by(&l, case.after(SOON)))?;
    let (_, from) = accepted.ok_or_else(|| case.breach("net.tcp_accept_by", "answered `None` with a connect queued"))?;
    let local = case.setup("net.local_addr", net.local_addr(&c))?;
    case.ensure(from == local, "net.tcp_accept", || format!("answered the peer {from:?}, not the connector's address {local:?}"))?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 4, &[]))?;
    let c = case.setup("net.unix_stream_connect_by", net.unix_stream_connect_by(&path, &[], case.after(SOON)))?;
    let c = c.ok_or_else(|| case.breach("net.unix_stream_connect_by", "answered `None` for a listener with room"))?;
    let accepted = case.setup("net.unix_stream_accept_by", net.unix_stream_accept_by(&l, case.after(SOON)))?;
    let (_, from) = accepted.ok_or_else(|| case.breach("net.unix_stream_accept_by", "answered `None` with a connect queued"))?;
    let local = case.setup("net.local_addr", net.local_addr(&c))?;
    let _ = w.fs().remove_file(&path);
    case.ensure(from == local, "net.unix_stream_accept", || format!("answered the peer {from:?}, not the connector's address {local:?}"))?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_seqpacket_listen", net.unix_seqpacket_listen(&path, 4, &[]))?;
    let c = case.setup("net.unix_seqpacket_connect_by", net.unix_seqpacket_connect_by(&path, &[], case.after(SOON)))?;
    let c = c.ok_or_else(|| case.breach("net.unix_seqpacket_connect_by", "answered `None` for a listener with room"))?;
    let accepted = case.setup("net.unix_seqpacket_accept_by", net.unix_seqpacket_accept_by(&l, case.after(SOON)))?;
    let (_, from) = accepted.ok_or_else(|| case.breach("net.unix_seqpacket_accept_by", "answered `None` with a connect queued"))?;
    let local = case.setup("net.local_addr", net.local_addr(&c))?;
    let _ = w.fs().remove_file(&path);
    case.ensure(from == local, "net.unix_seqpacket_accept", || {
        format!("answered the peer {from:?}, not the connector's address {local:?}")
    })
}

/// Checks an orderly close: after the peer's write shutdown, a receive answers the bytes sent
/// before it, and then `Ok(Some(0))`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn orderly_close<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("orderly_close", w.clock()), w.net());
    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    case.setup("net.send", net.send(&a, b"SPX"))?;
    case.setup("net.shutdown", net.shutdown(&a, Shutdown::Write))?;
    let mut buf = [0u8; 8];
    let first = case.served("net.recv_by", net.recv_by(&b, &mut buf, case.after(SOON)))?;
    case.ensure(matches!(first, Ok(Some(3))), "net.recv_by", || format!("answered {first:?} for the 3 bytes sent before the shutdown"))?;
    let end = case.served("net.recv_by", net.recv_by(&b, &mut buf, case.after(SOON)))?;
    case.ensure(matches!(end, Ok(Some(0))), "net.recv_by", || format!("answered {end:?} after the peer's shutdown, not `Ok(Some(0))`"))
}

/// Checks a receive into an empty buffer on a UDP socket: with none queued it answers `Ok(None)`;
/// with one datagram queued it answers `Ok(Some(0))`, and the datagram is gone.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn empty_recv_is_made<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("empty_recv_is_made", w.clock()), w.net());
    let a = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let b = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let to = ip_of(net, &case, &b)?;
    case.nothing_yet("net.recv", || net.recv(&b, &mut []))?;
    case.setup("net.send_to", net.send_to(&a, b"quote", to))?;
    case.setup("net.poll_by", net.poll_by(&b, Interest::READABLE, case.after(SOON)))?;
    let made = case.served("net.recv", net.recv(&b, &mut []))?;
    case.ensure(matches!(made, Ok(Some(0))), "net.recv", || {
        format!("answered {made:?} into an empty buffer with a datagram queued, not `Ok(Some(0))`")
    })?;
    case.nothing_yet("net.recv", || net.recv(&b, &mut [0u8; 8]))
}

/// Checks a loopback TCP stream.
///
/// Bytes arrive in order; sends of 1 MiB meet `Ok(None)`, never an error, once the stream is full
/// and the peer does not read; `send_by` on the full stream answers a count or "nothing yet" by
/// its deadline, never an error; and everything sent arrives once the peer reads.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn loopback_stream<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("loopback_stream", w.clock()), w.net());
    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 1, &[]))?;
    let at = ip_of(net, &case, &l)?;
    let tx = case.setup("net.tcp_connect_by", net.tcp_connect_by(at, &[], case.after(SOON)))?;
    let tx = tx.ok_or_else(|| case.breach("net.tcp_connect_by", "answered `None` for a listening loopback port"))?;
    let rx = case.setup("net.tcp_accept_by", net.tcp_accept_by(&l, case.after(SOON)))?;
    let (rx, _) = rx.ok_or_else(|| case.breach("net.tcp_accept_by", "answered `None` with a connect queued"))?;
    for part in [&b"SPX "[..], b"6050", b".25"] {
        case.setup("net.send_by", net.send_by(&tx, part, case.after(SOON)))?;
    }
    let mut got = Vec::new();
    let mut buf = [0u8; 64];
    while got.len() < 11 {
        match case.served("net.recv_by", net.recv_by(&rx, &mut buf, case.after(SOON)))? {
            Ok(Some(n)) if n > 0 => got.extend_from_slice(&buf[..n]),
            other => return Err(case.breach("net.recv_by", format!("answered {other:?} with bytes in flight"))),
        }
    }
    case.ensure(got == b"SPX 6050.25", "net.recv_by", || format!("answered {got:?}, not the bytes in the order sent"))?;

    let chunk = vec![7u8; 1 << 20];
    let mut queued = 0usize;
    loop {
        match case.served("net.send", case.at_once("net.send", || net.send(&tx, &chunk))?)? {
            Ok(Some(n)) if n > 0 && queued < 1 << 30 => queued += n,
            Ok(None) => break,
            other => return Err(case.breach("net.send", format!("answered {other:?} with {queued} bytes queued and nobody reading, not `Ok(None)` once full"))),
        }
    }
    let deadline = case.after(WAIT);
    match case.served("net.send_by", net.send_by(&tx, &chunk, deadline))? {
        Ok(more) => queued += more.unwrap_or(0),
        Err(e) => return Err(case.breach("net.send_by", format!("answered {e} on a full stream, where it answers a short count or `Ok(None)` at its deadline"))),
    }
    let late = w.clock().now().saturating_since(deadline);
    case.ensure(late < LATE, "net.send_by", || format!("answered {late:?} after its deadline"))?;
    let (big, mut sent) = (chunk, 0);
    let reader = net.clone();
    let mut drain = case.setup(
        "threads.spawn",
        w.threads().spawn("case-drain", move || {
            let mut buf = [0u8; 65536];
            let mut total = 0usize;
            while let Ok(Some(n)) = reader.recv_by(&rx, &mut buf, reader.now() + SOON) {
                if n == 0 {
                    break;
                }
                total += n;
            }
            total
        }),
    )?;
    while sent < big.len() {
        match case.served("net.send_by", net.send_by(&tx, &big[sent..], case.after(SOON)))? {
            Ok(Some(n)) if n > 0 => sent += n,
            other => return Err(case.breach("net.send_by", format!("answered {other:?} while the peer reads"))),
        }
    }
    case.setup("net.shutdown", net.shutdown(&tx, Shutdown::Write))?;
    let joined = case.served("threads.join_by", w.threads().join_by(&mut drain, case.after(SOON)))?;
    let total = matches!(joined, Ok(Some(Ok(n))) if n == queued + big.len());
    case.ensure(total, "net.recv_by", || format!("the reader ended {joined:?}, not with the {} bytes sent", queued + big.len()))
}

/// Checks a Unix connect to a listener whose backlog is full: it answers `Ok(None)`, and the
/// `_by` form connects once the listener accepts.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn unix_backlog_full<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("unix_backlog_full", w.clock()), w.net());
    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 0, &[]))?;
    let mut held = Vec::new();
    loop {
        let connected = match case
            .at_once("net.unix_stream_connect", || net.unix_stream_connect(&path, &[]))
            .and_then(|c| case.served("net.unix_stream_connect", c))
        {
            Ok(connected) => connected,
            Err(breach) => {
                let _ = w.fs().remove_file(&path);
                return Err(breach);
            }
        };
        match connected {
            Ok(Some(c)) if held.len() < 64 => held.push(c),
            Ok(None) => break,
            other => {
                let other = other.map(|c| c.map(drop));
                return Err(case.breach("net.unix_stream_connect", format!("answered {other:?} after {} connects to a listener of backlog 0", held.len())));
            }
        }
    }
    let (accepter, threads) = (net.clone(), w.threads().clone());
    let mut accepting = case.setup(
        "threads.spawn",
        w.threads().spawn("case-accept", move || {
            threads.park_by(accepter.now() + Duration::from_millis(20));
            let mut n = 0usize;
            let end = accepter.now() + SOON;
            while n <= 64 && accepter.now() < end {
                match accepter.unix_stream_accept_by(&l, accepter.now() + Duration::from_millis(200)) {
                    Ok(Some(_)) => n += 1,
                    Ok(None) => break,
                    Err(e) => return Err(e.kind()),
                }
            }
            Ok(n)
        }),
    )?;
    let connected = net.unix_stream_connect_by(&path, &[], case.after(SOON)).map(|c| c.map(drop));
    let accepted = w.threads().join_by(&mut accepting, case.after(SOON));
    let _ = w.fs().remove_file(&path);
    if matches!(accepted, Ok(Some(Ok(Err(io::ErrorKind::Unsupported))))) {
        return Err(case.unserved("net.unix_stream_accept_by"));
    }
    let connected = case.served("net.unix_stream_connect_by", connected)?;
    case.ensure(matches!(connected, Ok(Some(_))), "net.unix_stream_connect_by", || {
        format!("answered {connected:?}, where it connects once the listener accepts")
    })
}

/// Checks that a 2,000-byte datagram received into 1,500 bytes sets `RecvMeta::truncated`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn datagram_truncation<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("datagram_truncation", w.clock()), w.net());
    let a = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let b = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let to = ip_of(net, &case, &b)?;
    case.setup("net.send_to", net.send_to(&a, &[5u8; 2000], to))?;
    let mut buf = [0u8; 1500];
    let mut m = RecvMsg::new(&mut buf);
    let got = case.served("net.recv_msg_by", net.recv_msg_by(&b, &mut m, case.after(SOON)))?;
    case.ensure(matches!(got, Ok(Some(1500))), "net.recv_msg_by", || format!("answered {got:?} for 2,000 bytes into 1,500"))?;
    case.ensure(m.meta.truncated, "net.recv_msg_by", || "left `truncated` unset on a cut datagram".into())
}
/// How a `Net`'s `recv_fds` answered a message cut to fewer descriptors than were sent, when it
/// answered other than the contract says.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CutIncoherence {
    /// A call setting the cut up (`unix_seqpacket_pair`, `memfd_create`, `send_fds`) failed, or the
    /// send did not go within the second.
    #[error("setting up the cut: {0}")]
    Setup(#[source] io::Error),
    /// `recv_fds` answered `Ok` for two descriptors into room for one; `Ok(None)` is 0 and 0.
    #[error("`recv_fds` answered Ok(({bytes}, {fds} descriptors)) for two descriptors into room for one, not `FdsTruncated`")]
    NotCut {
        /// The bytes it answered.
        bytes: usize,
        /// The descriptors it answered.
        fds: usize,
    },
    /// The error carries no `FdsTruncated<Net::ReceivedFd>`: a part forwarding to another part's
    /// `recv_fds` that leaves the inner part's cut unchanged answers this.
    #[error(
        "`recv_fds`'s error carries no `FdsTruncated` of the part's own `Net::ReceivedFd`, so a caller's downcast misses it (a part forwarding `recv_fds` makes the cut its own with `FdsTruncated::rewrap`): {0}"
    )]
    NotOwn(#[source] io::Error),
    /// The cut holds other than the 3 bytes and 1 descriptor that arrived.
    #[error("the cut holds {bytes} bytes and {fds} descriptors, not the 3 bytes and 1 descriptor that arrived")]
    Miscounted {
        /// The bytes the cut holds.
        bytes: usize,
        /// The descriptors the cut holds.
        fds: usize,
    },
}

/// Checks that a world's `recv_fds` answers a cut message with the part's own received
/// descriptors.
///
/// It sends a memfd twice with 3 bytes over a [`unix_seqpacket_pair`](Net::unix_seqpacket_pair)
/// and receives with room for one, waiting at most a second. The answer must be an `io::Error`
/// carrying `FdsTruncated<Net::ReceivedFd>` with the 3 bytes and the 1 descriptor that arrived,
/// which is what a caller downcasts to by its world's [`ReceivedFdOf`]. A
/// part wrapping another breaks it by forwarding the inner part's error without
/// [`FdsTruncated::rewrap`].
///
/// # Errors
///
/// What `recv_fds` answered other than the contract says, as a [`CutIncoherence`].
pub fn fds_truncation<W: World>(w: &W) -> Result<(), CutIncoherence> {
    cut_recv_fds(w).map_err(|(_, incoherence)| incoherence)
}

/// [`fds_truncation`] as the list runs it: a set-up call that failed is the breach of that
/// call, so that a world that does not serve it is read as unserved, and any other answer is a
/// breach of `net.recv_fds_by`.
pub(super) fn fds_truncation_listed<W: World>(w: &W) -> Result<(), Breach> {
    let case = "fds_truncation";
    cut_recv_fds(w).map_err(|(call, incoherence)| match incoherence {
        CutIncoherence::Setup(source) => Breach::Setup { case, call, source },
        other => Breach::Answer {
            case,
            call,
            what: format!("answered a cut message otherwise than the contract says: {other}"),
        },
    })
}

/// Runs [`fds_truncation`]'s check, answering with what it found the call it was found at.
fn cut_recv_fds<W: World>(w: &W) -> Result<(), (&'static str, CutIncoherence)> {
    let setup = |call| move |e| (call, CutIncoherence::Setup(e));
    let (net, deadline) = (w.net(), w.clock().now() + Duration::from_secs(1));
    let (a, b) = net.unix_seqpacket_pair().map_err(setup("net.unix_seqpacket_pair"))?;
    let fd = w.os().memfd_create(c"fds-truncation", MemfdFlags::CLOEXEC).map_err(setup("os.memfd_create"))?;
    let sent = net.send_fds_by(&a, &[&fd, &fd], b"two", deadline).map_err(setup("net.send_fds_by"))?;
    if sent.is_none() {
        return Err(setup("net.send_fds_by")(io::ErrorKind::TimedOut.into()));
    }
    let received = |incoherence| ("net.recv_fds_by", incoherence);
    let mut buf = [0u8; 8];
    let e = match net.recv_fds_by(&b, &mut buf, 1, deadline) {
        Ok(Some((bytes, fds))) => return Err(received(CutIncoherence::NotCut { bytes, fds: fds.len() })),
        Ok(None) => return Err(received(CutIncoherence::NotCut { bytes: 0, fds: 0 })),
        Err(e) if e.kind() == io::ErrorKind::Unsupported => return Err(received(CutIncoherence::Setup(e))),
        Err(e) => e,
    };
    let Some(cut) = e.get_ref().and_then(|e| e.downcast_ref::<FdsTruncated<ReceivedFdOf<W>>>()) else {
        return Err(received(CutIncoherence::NotOwn(e)));
    };
    if cut.bytes != 3 || cut.fds.len() != 1 {
        return Err(received(CutIncoherence::Miscounted { bytes: cut.bytes, fds: cut.fds.len() }));
    }
    Ok(())
}
