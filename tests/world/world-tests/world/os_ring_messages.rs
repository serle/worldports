//! Conformance of the completion ring's message operations: a receive that lends what arrived
//! beside the bytes, a send to an address, a send with its metadata over IPv4 and IPv6, a
//! descriptor a peer attaches closed and never inherited, and every refusal handing its slot back.

use std::{
    fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::{AsFd, BorrowedFd},
    time::Duration,
};

use worldports::{AsDescriptor, Completion, Ecn, MemfdFlags, Net, RecvMeta, RecvMsg, RingOp, SendFlags, SendMeta, SendMsg, SockOpt, Token, World, prelude::*};
use worldports_host::{Host, parts};

use crate::{
    alike,
    net::{ip, soon},
    os_ring::small,
};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const LOOPBACK6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

/// A receive's metadata as the cases compare it, the sender named by whether it is `from`.
fn met(meta: Option<&RecvMeta>, from: SocketAddr) -> String {
    meta.map_or_else(
        || "no meta".to_owned(),
        |m| format!("len {} from the sender {} to {:?} {:?} cut {}", m.len, m.from == Some(from), m.dst, m.ecn, m.truncated),
    )
}

/// A completion's token, result and bytes.
fn shown(c: &impl Completion) -> String {
    let result = c
        .result()
        .map_or_else(|e| e.raw_os_error().map_or_else(|| format!("{:?}", e.kind()), |n| format!("errno {n}")), |n| n.to_string());
    format!("{}:{result} {:?}", c.token().0, String::from_utf8_lossy(&c.bytes()[..c.bytes().len().min(16)]))
}

/// The ring's message operations over UDP on the loopback, IPv4 and IPv6.
pub(crate) fn messages<W: World>(w: &W) -> Vec<String>
where
    for<'a> BorrowedFd<'a>: AsDescriptor<W::Os>,
    <W::Net as Net>::UdpSocket: AsFd,
{
    let (os, net) = (w.os(), w.net());
    let by = || w.clock().now() + Duration::from_secs(1);
    let mut out = Vec::new();
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let group = os.ring_recv_group(&ring).expect("ring_recv_group");
    let meta_opts = [SockOpt::PktInfo(true), SockOpt::RecvTos(true)];
    let any: SocketAddr = "127.0.0.1:0".parse().expect("an address");
    let mine = net.udp_bind(any, &meta_opts).expect("udp_bind");
    let peer = net.udp_bind(any, &meta_opts).expect("udp_bind");
    let (at, peer_at) = (ip(&net.local_addr(&mine).expect("local_addr")), ip(&net.local_addr(&peer).expect("local_addr")));
    let file = os.ring_register(&mut ring, &mine.as_fd()).expect("ring_register");

    // A receive lends the sender, the address it was sent to and the ECN codepoint.
    os.ring_push(&mut ring, RingOp::recv_msg(&file, group, Token(1))).map_err(|e| e.error).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    out.push(format!("nothing yet {:?}", os.ring_next(&mut ring).expect("ring_next").is_none()));
    let quote = SendMsg {
        bytes: b"SPX 5912.25",
        meta: SendMeta {
            to: Some(at),
            src: Some(LOOPBACK),
            ecn: Ecn::Ect0,
            segment: None,
            ..SendMeta::default()
        },
    };
    net.send_msg(&peer, &quote).expect("send_msg");
    os.ring_enter_by(&mut ring, 1, by()).expect("ring_enter_by");
    {
        let c = os.ring_next(&mut ring).expect("ring_next").expect("the receive");
        out.push(format!("received {} {}", shown(&c), met(c.meta(), peer_at)));
    }

    // A datagram longer than the slot fills it and is marked cut.
    os.ring_push(&mut ring, RingOp::recv_msg(&file, group, Token(2))).map_err(|e| e.error).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    net.send_to(&peer, &[b'C'; 5000], at).expect("send_to");
    os.ring_enter_by(&mut ring, 1, by()).expect("ring_enter_by");
    {
        let c = os.ring_next(&mut ring).expect("ring_next").expect("the receive");
        out.push(format!("long {:?} {}", c.result().ok(), met(c.meta(), peer_at)));
    }

    // A send to an address, then one with a source and an ECN codepoint.
    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPXW 6000C").expect("ring_fill");
    os.ring_push(&mut ring, RingOp::send_to(&file, s, peer_at, Token(3))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, by()).expect("ring_enter_by");
    out.push(format!("send_to {:?}", os.ring_next(&mut ring).expect("ring_next").map(|c| shown(&c))));
    let mut buf = [0u8; 64];
    let mut m = RecvMsg::new(&mut buf);
    let n = net.recv_msg_by(&peer, &mut m, by()).expect("recv_msg_by");
    let meta = m.meta;
    out.push(format!("the peer got {:?} {:?} {}", n, String::from_utf8_lossy(&buf[..n.unwrap_or(0)]), met(Some(&meta), at)));

    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPX 4500P").expect("ring_fill");
    let meta = SendMeta {
        to: Some(peer_at),
        src: Some(LOOPBACK),
        ecn: Ecn::Ect1,
        segment: None,
        ..SendMeta::default()
    };
    let zero_copy = SendMeta { flags: SendFlags::ZEROCOPY, ..meta };
    let refused = os
        .ring_push(&mut ring, RingOp::send_msg(&file, s, zero_copy, Token(4)))
        .expect_err("a zero-copy send is the ring's own operation");
    out.push(format!("zero-copy send_msg {:?}", refused.error.kind()));
    let s = refused.value.into_slot().expect("the operation's slot");
    os.ring_push(&mut ring, RingOp::send_msg(&file, s, meta, Token(4))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, by()).expect("ring_enter_by");
    out.push(format!("send_msg {:?}", os.ring_next(&mut ring).expect("ring_next").map(|c| shown(&c))));
    let mut m = RecvMsg::new(&mut buf);
    let n = net.recv_msg_by(&peer, &mut m, by()).expect("recv_msg_by");
    let meta = m.meta;
    out.push(format!("the peer got {n:?} {}", met(Some(&meta), at)));

    // Over IPv6, a connected socket with only an ECN codepoint: the socket's family, recorded
    // at its register, picks `IPV6_TCLASS`.
    let any6: SocketAddr = "[::1]:0".parse().expect("an address");
    let mine6 = net.udp_bind(any6, &[]).expect("udp_bind");
    let peer6 = net.udp_bind(any6, &meta_opts).expect("udp_bind");
    let (at6, peer6_at) = (ip(&net.local_addr(&mine6).expect("local_addr")), ip(&net.local_addr(&peer6).expect("local_addr")));
    net.udp_connect(&mine6, peer6_at).expect("udp_connect");
    let file6 = os.ring_register(&mut ring, &mine6.as_fd()).expect("ring_register");
    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"VIX 14").expect("ring_fill");
    let meta = SendMeta { ecn: Ecn::Ce, ..SendMeta::default() };
    os.ring_push(&mut ring, RingOp::send_msg(&file6, s, meta, Token(5))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, by()).expect("ring_enter_by");
    out.push(format!("send_msg over IPv6 {:?}", os.ring_next(&mut ring).expect("ring_next").map(|c| shown(&c))));
    let mut m = RecvMsg::new(&mut buf);
    let n = net.recv_msg_by(&peer6, &mut m, by()).expect("recv_msg_by");
    let meta = m.meta;
    out.push(format!("the IPv6 peer got {n:?} {}", met(Some(&meta), at6)));
    out.push(format!("to {}", meta.dst == Some(LOOPBACK6)));

    // A refused push hands its slot back, and a stale claim is refused.
    let s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_unregister(&mut ring, file6).expect("ring_unregister");
    let foreign = os.ring_setup(small()).expect("ring_setup");
    let refused = os
        .ring_push(&mut ring, RingOp::recv_msg(&file, os.ring_recv_group(&foreign).expect("ring_recv_group"), Token(6)))
        .expect_err("another ring's pool");
    out.push(format!("another ring's pool {:?}", refused.error.kind()));
    let mut foreign = foreign;
    let theirs = os.ring_register(&mut foreign, &mine.as_fd()).expect("ring_register");
    let refused = os.ring_push(&mut ring, RingOp::send_to(&theirs, s, peer_at, Token(8))).expect_err("another ring's file");
    out.push(format!("another ring's file {:?}", refused.error.kind()));
    let s = refused.value.into_slot().expect("the slot, handed back");
    os.ring_unregister(&mut foreign, theirs).expect("ring_unregister");
    let refused = os.ring_push(&mut ring, RingOp::send_to(&file, s, peer_at, Token(7))).map_err(|e| e.error);
    out.push(format!("an empty slot sends {:?}", refused.map(|()| "pushed")));
    os.ring_enter_by(&mut ring, 1, by()).expect("ring_enter_by");
    out.push(format!("empty send {:?}", os.ring_next(&mut ring).expect("ring_next").map(|c| shown(&c))));
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
    let st = os.ring_stats(&ring).expect("ring_stats");
    out.push(format!("end in flight {} lent {}", st.in_flight, st.lent));
    out
}

/// Doors: `os.ring_push`, `RingOp::recv_msg`, `RingOp::send_to`, `RingOp::send_msg`,
/// `Completion::meta`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn ring_messages_answer_alike() {
    let host = messages(&Host);
    assert_eq!(
        host,
        [
            "nothing yet true",
            "received 1:11 \"SPX 5912.25\" len 11 from the sender true to Some(127.0.0.1) Ect0 cut false",
            "long Some(4096) len 4096 from the sender true to Some(127.0.0.1) NotEct cut true",
            "send_to Some(\"3:10 \\\"\\\"\")",
            "the peer got Some(10) \"SPXW 6000C\" len 10 from the sender true to Some(127.0.0.1) NotEct cut false",
            "zero-copy send_msg Unsupported",
            "send_msg Some(\"4:9 \\\"\\\"\")",
            "the peer got Some(9) len 9 from the sender true to Some(127.0.0.1) Ect1 cut false",
            "send_msg over IPv6 Some(\"5:6 \\\"\\\"\")",
            "the IPv6 peer got Some(6) len 6 from the sender true to Some(::1) Ce cut false",
            "to true",
            "another ring's pool InvalidInput",
            "another ring's file InvalidInput",
            "an empty slot sends Ok(\"pushed\")",
            "empty send Some(\"7:0 \\\"\\\"\")",
            "end in flight 0 lent 0",
        ]
    );
    alike(&host, &messages(&parts! {}));
}

/// The descriptors this process holds, by number: the directory listing them is closed before
/// each is checked open, so its own descriptor is not among them.
fn open_fds() -> Vec<i32> {
    let listed: Vec<i32> = fs::read_dir("/proc/self/fd")
        .expect("/proc/self/fd")
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    // SAFETY: `F_GETFD` reads a descriptor's flags and touches no memory.
    listed.into_iter().filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0).collect()
}

/// A descriptor a peer attaches to a message the ring receives is installed close-on-exec, so a
/// concurrent `exec` never inherits it, and closed when the completion is read: the metadata has
/// no place for it.
pub(crate) fn attached<W: World>(w: &W) -> Vec<String>
where
    for<'a> BorrowedFd<'a>: AsDescriptor<W::Os>,
    <W::Net as Net>::UnixSeqpacket: AsFd,
{
    let (os, net) = (w.os(), w.net());
    let mut out = Vec::new();
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let group = os.ring_recv_group(&ring).expect("ring_recv_group");
    let (mine, theirs) = net.unix_seqpacket_pair().expect("unix_seqpacket_pair");
    let file = os.ring_register(&mut ring, &mine.as_fd()).expect("ring_register");
    let memfd = os.memfd_create(c"attached", MemfdFlags::CLOEXEC).expect("memfd_create");
    os.ring_push(&mut ring, RingOp::recv_msg(&file, group, Token(1))).map_err(|e| e.error).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    let before = open_fds();
    net.send_fds_by(&theirs, &[&memfd, &memfd], b"two", soon(w)).expect("send_fds_by");
    os.ring_enter_by(&mut ring, 1, w.clock().now() + Duration::from_secs(1)).expect("ring_enter_by");
    let installed: Vec<i32> = open_fds().into_iter().filter(|fd| !before.contains(fd)).collect();
    let cloexec = installed.iter().all(|&fd| {
        // SAFETY: `F_GETFD` reads a descriptor's flags and touches no memory.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        flags >= 0 && flags & libc::FD_CLOEXEC != 0
    });
    out.push(format!("installed {} close-on-exec {cloexec}", installed.len()));
    {
        let c = os.ring_next(&mut ring).expect("ring_next").expect("the receive");
        out.push(format!("received {}", shown(&c)));
    }
    out.push(format!("left open {}", open_fds().iter().filter(|fd| installed.contains(fd)).count()));
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
    out
}

/// Doors: `RingOp::recv_msg`, `Completion::meta`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_descriptor_attached_to_a_ring_message_is_closed() {
    if !crate::alone() {
        return;
    }
    let host = attached(&Host);
    assert_eq!(host, ["installed 2 close-on-exec true", "received 1:3 \"two\"", "left open 0"]);
    alike(&host, &attached(&parts! {}));
}
