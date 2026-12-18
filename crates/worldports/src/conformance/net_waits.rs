//! The network's waits: every plain call answers "nothing yet" at once on a blocking socket, and
//! every `_by` form at its deadline.

use std::{format, vec::Vec};

use super::{
    Breach,
    case::{Case, SOON, blocking, nothing_yet_rescued},
    net::{ip_of, loopback, socket_path},
};
use crate::{Clock, Fs, Interest, Net, RecvMsg, Shutdown, World};

/// Fills `s`'s send buffer until a send answers `Ok(None)`.
pub(super) fn fill<N: Net, C: Clock>(net: &N, case: &Case<C>, s: &N::UnixStream) -> Result<(), Breach> {
    let chunk = [0u8; 4096];
    for _ in 0..100_000 {
        match case.served("net.send", case.at_once("net.send", || net.send(s, &chunk))?)? {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(()),
            Err(e) => return Err(case.breach("net.send", format!("answered {e} filling a stream nobody reads"))),
        }
    }
    Err(case.breach("net.send", "never answered `Ok(None)` on a stream nobody reads"))
}

/// Checks the non-blocking rule of the network: each plain call answers `Ok(None)` at once.
///
/// The byte calls run on sockets made blocking first, since each passes the kernel its own
/// per-call no-wait flag: `recv`, `recv_from`, `recv_msg`, `recv_batch`, `recv_fds`,
/// `recv_errqueue`, `poll`, and a `send` on a full stream. `tcp_accept` and `unix_stream_accept`
/// run on the world's own listeners, as `accept4(2)` has no such flag. None answers
/// `WouldBlock`, and none waits.
///
/// A call still waiting after a second is freed by a world thread (bytes sent, a connect made,
/// the peer drained) so the case reports it instead of hanging.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn net_nothing_yet_is_none<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("nothing_yet_is_none", w.clock()), w.net());
    let mut buf = [0u8; 64];

    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    blocking(w, &case, &a)?;
    let peer = net.clone();
    nothing_yet_rescued(w, &case, "net.recv", || net.recv(&a, &mut buf), move || drop(peer.send(&b, b"late")))?;

    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    blocking(w, &case, &a)?;
    let peer = net.clone();
    nothing_yet_rescued(w, &case, "net.poll", || net.poll(&a, Interest::READABLE), move || drop(peer.send(&b, b"late")))?;

    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    fill(net, &case, &a)?;
    blocking(w, &case, &a)?;
    let peer = net.clone();
    let drain = move || {
        let mut sink = [0u8; 65536];
        while let Ok(Some(n)) = peer.recv(&b, &mut sink) {
            if n == 0 {
                break;
            }
        }
    };
    nothing_yet_rescued(w, &case, "net.send", || net.send(&a, &[1u8; 4096]), drain)?;

    for call in ["net.recv_from", "net.recv_msg", "net.recv_batch", "net.recv_errqueue"] {
        let rx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
        let tx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
        let to = ip_of(net, &case, &rx)?;
        blocking(w, &case, &rx)?;
        let peer = net.clone();
        let late = move || drop(peer.send_to(&tx, b"late", to));
        match call {
            "net.recv_from" => nothing_yet_rescued(w, &case, call, || net.recv_from(&rx, &mut buf), late)?,
            "net.recv_msg" => nothing_yet_rescued(w, &case, call, || net.recv_msg(&rx, &mut RecvMsg::new(&mut buf)), late)?,
            "net.recv_batch" => {
                let (mut one, mut two) = ([0u8; 16], [0u8; 16]);
                let mut msgs = [RecvMsg::new(&mut one), RecvMsg::new(&mut two)];
                nothing_yet_rescued(w, &case, call, || net.recv_batch(&rx, &mut msgs), late)?;
            }
            _ => nothing_yet_rescued(w, &case, call, || net.recv_errqueue(&rx), late)?,
        }
    }

    let (a, b) = case.setup("net.unix_seqpacket_pair", net.unix_seqpacket_pair())?;
    blocking(w, &case, &a)?;
    let peer = net.clone();
    nothing_yet_rescued(
        w,
        &case,
        "net.recv_fds",
        || net.recv_fds(&a, &mut buf, 1).map(|r| r.map(|(n, fds)| (n, fds.len()))),
        move || drop(peer.send(&b, b"late")),
    )?;

    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 4, &[]))?;
    let at = ip_of(net, &case, &l)?;
    let peer = net.clone();
    nothing_yet_rescued(
        w,
        &case,
        "net.tcp_accept",
        || net.tcp_accept(&l).map(|r| r.map(|(_, from)| from)),
        move || drop(peer.tcp_connect_by(at, &[], peer.now() + SOON)),
    )?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 4, &[]))?;
    let (peer, theirs) = (net.clone(), path.clone());
    let accepted = nothing_yet_rescued(
        w,
        &case,
        "net.unix_stream_accept",
        || net.unix_stream_accept(&l).map(|r| r.map(|(_, from)| from)),
        move || {
            drop(peer.unix_stream_connect(&theirs, &[]));
        },
    );
    let _ = w.fs().remove_file(&path);
    accepted
}

/// Checks that every `_by` form of the network answers `Ok(None)` at its deadline.
///
/// With nothing to do, each answers no sooner than its deadline on the world's clock, and at
/// once for a deadline already passed. The byte calls run on sockets made blocking first:
/// `recv_by`, `recv_from_by`, `recv_msg_by`, `recv_batch_by`, `recv_fds_by`, `recv_errqueue_by`,
/// `poll_by`, and `send_by` on a full stream; the accepts on the world's own listeners:
/// `tcp_accept_by`, `unix_stream_accept_by`, `unix_seqpacket_accept_by`; and
/// `unix_stream_connect_by` to a full backlog.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn net_deadline_is_none<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("deadline_is_none", w.clock()), w.net());
    let mut buf = [0u8; 64];

    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    blocking(w, &case, &a)?;
    case.nothing_by("net.recv_by", |by| net.recv_by(&a, &mut buf, by))?;
    case.nothing_by("net.poll_by", |by| net.poll_by(&a, Interest::READABLE, by))?;
    fill(net, &case, &a)?;
    case.nothing_by("net.send_by", |by| net.send_by(&a, &[1u8; 4096], by))?;
    case.setup("net.shutdown", net.shutdown(&b, Shutdown::Both))?;

    let rx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    blocking(w, &case, &rx)?;
    case.nothing_by("net.recv_from_by", |by| net.recv_from_by(&rx, &mut buf, by))?;
    case.nothing_by("net.recv_msg_by", |by| net.recv_msg_by(&rx, &mut RecvMsg::new(&mut buf), by))?;
    case.nothing_by("net.recv_batch_by", |by| {
        let (mut one, mut two) = ([0u8; 16], [0u8; 16]);
        net.recv_batch_by(&rx, &mut [RecvMsg::new(&mut one), RecvMsg::new(&mut two)], by)
    })?;
    case.nothing_by("net.recv_errqueue_by", |by| net.recv_errqueue_by(&rx, by))?;

    let (a, _b) = case.setup("net.unix_seqpacket_pair", net.unix_seqpacket_pair())?;
    blocking(w, &case, &a)?;
    case.nothing_by("net.recv_fds_by", |by| net.recv_fds_by(&a, &mut buf, 1, by).map(|r| r.map(|(n, fds)| (n, fds.len()))))?;

    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 4, &[]))?;
    case.nothing_by("net.tcp_accept_by", |by| net.tcp_accept_by(&l, by).map(|r| r.map(|(_, from)| from)))?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 0, &[]))?;
    let accepts = case.nothing_by("net.unix_stream_accept_by", |by| net.unix_stream_accept_by(&l, by).map(|r| r.map(|(_, from)| from)));
    let mut held = Vec::new();
    let mut filled = Ok(());
    while held.len() <= 64 {
        match case.served("net.unix_stream_connect", net.unix_stream_connect(&path, &[])) {
            Ok(Ok(Some(c))) => held.push(c),
            Ok(_) => break,
            Err(unserved) => {
                filled = Err(unserved);
                break;
            }
        }
    }
    let connects = filled.and_then(|()| case.nothing_by("net.unix_stream_connect_by", |by| net.unix_stream_connect_by(&path, &[], by).map(|r| r.map(drop))));
    let _ = w.fs().remove_file(&path);
    accepts?;
    connects?;

    let path = socket_path(w, &case)?;
    let l = case.setup("net.unix_seqpacket_listen", net.unix_seqpacket_listen(&path, 4, &[]))?;
    let accepts = case.nothing_by("net.unix_seqpacket_accept_by", |by| net.unix_seqpacket_accept_by(&l, by).map(|r| r.map(|(_, from)| from)));
    let _ = w.fs().remove_file(&path);
    accepts
}
