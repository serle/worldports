//! The cases of descriptors handed between processes: a message of descriptors and bytes cut
//! short, and the identity and the credentials of the process at each end of a socket.

use core::{fmt::Debug, time::Duration};
use std::{format, io};

use super::{
    Breach,
    case::{Case, SOON},
    child::{Forker, in_child},
    net::{ip_of, loopback, socket_path},
};
use crate::{FdsTruncated, Fs, MemfdFlags, Net, Os, PeerCredentials, Pid, ReceivedFdOf, World, errno_of};

/// The call both cases of a peer's credentials check.
const CREDENTIALS: &str = "net.peer_credentials";

/// The kernel's `ENODATA`.
const ENODATA: i32 = 61;

/// Checks a message of three descriptors and 64 bytes over a sequenced-packet pair.
///
/// Received whole, it is the 64 bytes and three descriptors. Received into a buffer of 8 bytes,
/// it is refused with [`FdsTruncated`] marked `bytes_cut`, holding the 8 bytes' count and all
/// three descriptors. Received with room for one descriptor, it is refused marked `fds_cut`,
/// holding the one.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn fds_with_bytes<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("fds_with_bytes", w.clock()), w.net());
    let deadline = case.after(Duration::from_secs(1));
    let (a, b) = case.setup("net.unix_seqpacket_pair", net.unix_seqpacket_pair())?;
    let fd = case.setup("os.memfd_create", w.os().memfd_create(c"fds-with-bytes", MemfdFlags::CLOEXEC))?;
    let bytes = [0x5a_u8; 64];
    let send = || case.setup("net.send_fds_by", net.send_fds_by(&a, &[&fd, &fd, &fd], &bytes, deadline));
    send()?;
    let mut buf = [0_u8; 128];
    let whole = case.setup("net.recv_fds_by", net.recv_fds_by(&b, &mut buf, 3, deadline))?;
    let (n, fds) = whole.ok_or_else(|| case.breach("net.recv_fds_by", "answered nothing by its deadline for a message sent"))?;
    case.ensure(n == 64 && fds.len() == 3 && buf[..64] == bytes, "net.recv_fds_by", || {
        format!("received {n} bytes and {} descriptors of 64 and 3", fds.len())
    })?;
    send()?;
    let mut small = [0_u8; 8];
    let cut = cut_of::<W, _>(&case, "net.recv_fds_by", net.recv_fds_by(&b, &mut small, 3, deadline))?;
    case.ensure(cut.bytes_cut && !cut.fds_cut && cut.bytes == 8 && cut.fds.len() == 3, "net.recv_fds_by", || {
        format!("refused a message of 64 bytes into 8 as {cut:?}, not its bytes cut to 8 with all 3 descriptors")
    })?;
    send()?;
    let cut = cut_of::<W, _>(&case, "net.recv_fds_by", net.recv_fds_by(&b, &mut buf, 1, deadline))?;
    case.ensure(!cut.bytes_cut && cut.fds_cut && cut.bytes == 64 && cut.fds.len() == 1, "net.recv_fds_by", || {
        format!("refused a message of 3 descriptors into room for 1 as {cut:?}, not its descriptors cut to 1")
    })
}

/// The cut `call`'s `answer` was refused with, or the breach of an answer that is no refusal.
pub(super) fn cut_of<W: World, T: Debug>(case: &Case<W::Clock>, call: &'static str, answer: io::Result<Option<T>>) -> Result<FdsTruncated<ReceivedFdOf<W>>, Breach> {
    let e = match case.served(call, answer)? {
        Ok(got) => return Err(case.breach(call, format!("answered Ok({got:?}) for a message cut short"))),
        Err(e) => e,
    };
    let kind = e.kind();
    match e.into_inner().map(|inner| inner.downcast::<FdsTruncated<ReceivedFdOf<W>>>()) {
        Some(Ok(cut)) => Ok(*cut),
        _ => Err(case.breach(call, format!("refused a message cut short with an error of kind {kind:?} holding no `FdsTruncated`"))),
    }
}

/// Checks the identity calls: two pidfds of this process answer one identity, which is
/// [`Os::self_identity`]'s, and the peer of either end of a pair this process made is this
/// process.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn peer_identity<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("peer_identity", w.clock()), w.os());
    let me = case.setup("os.self_identity", os.self_identity())?;
    let pidfd = case.setup("os.pidfd_open", os.pidfd_open(os.getpid()))?;
    let of_pidfd = case.setup("os.process_identity", os.process_identity(&pidfd))?;
    case.ensure(of_pidfd == me, "os.process_identity", || format!("a pidfd of this process answered {of_pidfd:?}, not {me:?}"))?;
    let (a, b) = case.setup("net.unix_seqpacket_pair", w.net().unix_seqpacket_pair())?;
    for end in [&a, &b] {
        let peer = case.setup("os.peer_pidfd", os.peer_pidfd(end))?;
        let identity = case.setup("os.process_identity", os.process_identity(&peer))?;
        case.ensure(identity == me, "os.peer_pidfd", || format!("the peer of a pair this process made is {identity:?}, not {me:?}"))?;
    }
    Ok(())
}

/// Checks identity across a fork: a forked child's own identity is not its parent's, and the peer
/// of a pair the parent made before the fork is still the parent, at the child's end as at the
/// parent's.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's check fails.
pub fn identity_after_fork<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, os) = (Case::new("identity_after_fork", w.clock()), w.os());
    let parent = case.setup("os.self_identity", os.self_identity())?;
    let (a, b) = case.setup("net.unix_seqpacket_pair", w.net().unix_seqpacket_pair())?;
    in_child(case.name, forker, || {
        let child = case.setup("os.self_identity", os.self_identity())?;
        case.ensure(child != parent, "os.self_identity", || format!("a forked child answered its parent's identity {parent:?}"))?;
        let peer = case.setup("os.peer_pidfd", os.peer_pidfd(&b))?;
        let identity = case.setup("os.process_identity", os.process_identity(&peer))?;
        case.ensure(identity == parent, "os.peer_pidfd", || {
            format!("in a forked child the peer of its parent's pair is {identity:?}, not the parent {parent:?}")
        })
    })?;
    let peer = case.setup("os.peer_pidfd", os.peer_pidfd(&a))?;
    let identity = case.setup("os.process_identity", os.process_identity(&peer))?;
    case.ensure(identity == parent, "os.peer_pidfd", || {
        format!("after a fork the peer of the parent's own pair is {identity:?}, not {parent:?}")
    })
}

/// Checks the credentials of a socket's peer.
///
/// Both ends of a pair this process made, and both ends of a named stream it connected to
/// itself, name this process and its user. A TCP connection has no peer recorded, and is refused
/// with `ENODATA`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn peer_credentials<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net, os) = (Case::new("peer_credentials", w.clock()), w.net(), w.os());
    let (pid, uid) = (Some(os.getpid()), os.geteuid());
    let is_me = |what: &str, answer: io::Result<PeerCredentials>| {
        let peer = case.setup(CREDENTIALS, answer)?;
        case.ensure(peer.pid == pid && peer.uid == uid, CREDENTIALS, || {
            format!("the peer of {what} is {peer:?}, not this process, {pid:?} of user {uid}")
        })
    };
    let (a, b) = case.setup("net.unix_seqpacket_pair", net.unix_seqpacket_pair())?;
    is_me("the first end of a pair", net.peer_credentials(&a))?;
    is_me("the second end of a pair", net.peer_credentials(&b))?;

    let path = socket_path(w, &case)?;
    let listener = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 1, &[]))?;
    let connected = net.unix_stream_connect(&path, &[]);
    let accepted = net.unix_stream_accept_by(&listener, case.after(SOON));
    let _ = w.fs().remove_file(&path);
    let connected = case.setup("net.unix_stream_connect", connected)?;
    let connected = connected.ok_or_else(|| case.breach("net.unix_stream_connect", "answered `None` for an empty backlog"))?;
    let accepted = case.setup("net.unix_stream_accept_by", accepted)?;
    let (accepted, _) = accepted.ok_or_else(|| case.breach("net.unix_stream_accept_by", "answered `None` with a connect queued"))?;
    is_me("a connecting socket", net.peer_credentials(&connected))?;
    is_me("an accepted socket", net.peer_credentials(&accepted))?;

    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 1, &[]))?;
    let tcp = case.setup("net.tcp_connect_by", net.tcp_connect_by(ip_of(net, &case, &l)?, &[], case.after(SOON)))?;
    let tcp = tcp.ok_or_else(|| case.breach("net.tcp_connect_by", "answered `None` for a listening loopback port"))?;
    let answer = case.served(CREDENTIALS, net.peer_credentials(&tcp))?;
    case.ensure(matches!(&answer, Err(e) if errno_of(e) == Some(ENODATA)), CREDENTIALS, || {
        format!("answered {answer:?} for a TCP connection, which records no peer, not `ENODATA`")
    })
}

/// Checks the credentials of a peer that has gone.
///
/// This process, and then a forked child of it, connects, says its process ID and closes, the
/// child by exiting. The socket accepted after that still names the one that connected, and its
/// user.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's connect fails.
pub fn peer_credentials_after_exit<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, net, os) = (Case::new("peer_credentials_after_exit", w.clock()), w.net(), w.os());
    let path = socket_path(w, &case)?;
    let listener = case.setup("net.unix_stream_listen", net.unix_stream_listen(&path, 1, &[]))?;
    let connect = || {
        let s = case.setup("net.unix_stream_connect", net.unix_stream_connect(&path, &[]))?;
        let s = s.ok_or_else(|| case.breach("net.unix_stream_connect", "answered `None` for an empty backlog"))?;
        case.setup("net.send", net.send(&s, &os.getpid().as_raw().to_ne_bytes())).map(drop)
    };
    let names_its_peer = || {
        let accepted = case.setup("net.unix_stream_accept_by", net.unix_stream_accept_by(&listener, case.after(SOON)))?;
        let (s, _) = accepted.ok_or_else(|| case.breach("net.unix_stream_accept_by", "answered `None` with a connect queued"))?;
        let peer = case.setup(CREDENTIALS, net.peer_credentials(&s))?;
        let mut said = [0u8; 4];
        case.setup("net.recv", net.recv(&s, &mut said))?;
        let (pid, uid) = (Pid::from_raw(i32::from_ne_bytes(said)), os.geteuid());
        case.ensure(peer.pid == pid && peer.uid == uid, CREDENTIALS, || {
            format!("a peer that connected and closed is {peer:?}, not {pid:?} of user {uid}")
        })
    };
    let checked = connect()
        .and_then(|()| names_its_peer())
        .and_then(|()| in_child(case.name, forker, connect))
        .and_then(|()| names_its_peer());
    let _ = w.fs().remove_file(&path);
    checked
}
