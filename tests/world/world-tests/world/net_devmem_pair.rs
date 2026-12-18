//! A devmem send on a real card: bytes of a udmabuf the card reads itself, over two ports cabled
//! to each other, each in its own network namespace.
//!
//! One process cannot hold both ports, so each end is a process of its own. The test runs itself
//! twice: `WORLDPORTS_DEVMEM_PAIR_RUN` and `WORLDPORTS_DEVMEM_PAIR_PEER_RUN` are each a command
//! that runs its arguments at one end, with `WORLDPORTS_DEVMEM_IF` set to that end's interface,
//! `WORLDPORTS_DEVMEM_IP` to its address and `WORLDPORTS_DEVMEM_PEER_IP` to the other end's. The
//! first is the near end, which binds the udmabuf for sends and sends from it; the second is the
//! far end, which listens, says so on its output (the near end's input), and checks every byte
//! that arrives. With neither variable the test says it is skipped.
//!
//! The send binding asks no capability, so neither end needs one. With
//! `WORLDPORTS_DEVMEM_RX_REFUSED` set and `CAP_NET_ADMIN` at the near end, it also checks that a
//! receive bind on a card without header split is refused with the kernel's words.

use std::{
    env,
    fs::File,
    io::{self, BufRead as _, BufReader, Write as _},
    net::{IpAddr, SocketAddr},
    os::{fd::AsFd as _, unix::fs::FileExt as _},
    process::{Command, Stdio},
    time::Duration,
};

use worldports::{DmaBuf, MemfdFlags, NetlinkRefusal, Seals, Shutdown, SockOpt, TxReport, World, prelude::*};
use worldports_host::Host;

/// The test's name, as the harness takes it.
const TEST: &str = "net_devmem_pair::a_devmem_send_arrives_byte_for_byte";
/// The bytes sent: 64 pages of the udmabuf.
const LEN: usize = 64 * 4096;
/// The far end's port.
const PORT: u16 = 7_811;

/// The byte at `i` of the udmabuf, and so of the stream.
#[expect(clippy::cast_possible_truncation, reason = "a remainder below 251")]
const fn byte(i: usize) -> u8 {
    (i % 251) as u8
}

/// Starts this test again under the command `run`, as the end `role`.
fn end_under(run: &str, role: &str) -> Command {
    let mut words = run.split_whitespace();
    let mut command = Command::new(words.next().expect("a command"));
    command.args(words).args(["env", &format!("WORLDPORTS_DEVMEM_PAIR_ROLE={role}")]);
    command.arg(env::current_exe().expect("this test binary")).args(["--exact", TEST, "--nocapture", "--test-threads", "1"]);
    command
}

/// A byte range sent with `send_devmem` from a udmabuf bound for sends arrives at the peer as
/// sent, and the error queue reports the sends done.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_devmem_send_arrives_byte_for_byte() {
    if let Ok(ifname) = env::var("WORLDPORTS_DEVMEM_IF") {
        let fact = |name: &str| env::var(name).ok().and_then(|v| v.parse::<IpAddr>().ok()).unwrap_or_else(|| panic!("{name}, an address"));
        match env::var("WORLDPORTS_DEVMEM_PAIR_ROLE").as_deref() {
            Ok("far") => far(fact("WORLDPORTS_DEVMEM_IP")),
            _ => near(&ifname, fact("WORLDPORTS_DEVMEM_PEER_IP")),
        }
        return;
    }
    let (Ok(near), Ok(far)) = (env::var("WORLDPORTS_DEVMEM_PAIR_RUN"), env::var("WORLDPORTS_DEVMEM_PAIR_PEER_RUN")) else {
        let _ = writeln!(io::stderr(), "skipped {TEST}: set WORLDPORTS_DEVMEM_PAIR_RUN and WORLDPORTS_DEVMEM_PAIR_PEER_RUN");
        return;
    };
    let mut far = end_under(&far, "far").stdout(Stdio::piped()).spawn().expect("the far end starts");
    let from_far = far.stdout.take().expect("piped");
    let near = end_under(&near, "near").stdin(from_far).status().expect("the near end starts");
    let far = far.wait().expect("the far end ends");
    assert!(near.success() && far.success(), "the near end: {near}; the far end: {far}");
}

/// The far end: listens at `ip`, says so, and checks the stream byte for byte to its close.
fn far(ip: IpAddr) {
    let w = Host;
    let net = w.net();
    let soon = || w.clock().now() + Duration::from_secs(10);
    let l = net.tcp_listen(SocketAddr::new(ip, PORT), 1, &[]).expect("tcp_listen");
    println!("listening");
    io::stdout().flush().expect("the near end reads");
    let (s, _) = net.tcp_accept_by(&l, soon()).expect("tcp_accept_by").expect("the near end connects");
    let (mut buf, mut at) = (vec![0u8; 1 << 16], 0);
    loop {
        let n = net.recv_by(&s, &mut buf, soon()).expect("recv_by").expect("bytes in time");
        if n == 0 {
            break;
        }
        let wrong = buf[..n].iter().enumerate().find(|(i, b)| **b != byte(at + i));
        assert!(wrong.is_none(), "byte {} arrived as {:?}", at + wrong.map_or(0, |w| w.0), wrong.map(|w| w.1));
        at += n;
    }
    assert_eq!(at, LEN, "the bytes that arrived");
    let _ = writeln!(io::stderr(), "far end: {at} bytes arrived as sent");
}

/// The near end: fills a udmabuf, binds it for sends on `ifname`, and sends all of it to `peer`
/// with `send_devmem`, waiting for the error queue to report the sends done.
fn near(ifname: &str, peer: IpAddr) {
    let w = Host;
    let (os, net) = (w.os(), w.net());
    let soon = || w.clock().now() + Duration::from_secs(10);
    let fd = os.memfd_create(c"devmem-send", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING).expect("memfd_create");
    let file = File::from(fd.as_fd().try_clone_to_owned().expect("dup"));
    file.set_len(LEN as u64).expect("set_len");
    let pattern: Vec<u8> = (0..LEN).map(byte).collect();
    file.write_all_at(&pattern, 0).expect("write the pattern");
    os.add_seals(&fd, Seals::SHRINK).expect("add_seals");
    let buf: DmaBuf<_> = os.udmabuf_create(&fd, 0..LEN).expect("udmabuf_create");
    let ifindex = net.if_nametoindex(ifname).expect("if_nametoindex");
    let binding = net.devmem_bind_tx(ifindex, &buf).expect("devmem_bind_tx");
    let _ = writeln!(io::stderr(), "near end: binding {} on {ifname}", binding.id());
    // The far end's harness writes its own words first, the test's name on the word's line.
    let heard = BufReader::new(io::stdin()).lines().map_while(Result::ok).any(|line| line.ends_with("listening"));
    assert!(heard, "the far end's word");
    let s = net
        .tcp_connect_by(SocketAddr::new(peer, PORT), &[SockOpt::ZeroCopy(true)], soon())
        .expect("tcp_connect_by")
        .expect("connected in time");
    let (mut at, mut sends) = (0u64, 0u64);
    while at < LEN as u64 {
        // SAFETY: `s` has no TCP-MD5 or TCP-AO key and no IPsec route, over a card whose
        // scatter-gather is on (as this machine's pair ports are left).
        match unsafe { net.send_devmem(&s, &binding, at..LEN as u64) }.expect("send_devmem") {
            Some(n) => (at, sends) = (at + n as u64, sends + 1),
            None => drop(net.poll_by(&s, worldports::Interest::WRITABLE, soon()).expect("poll_by")),
        }
    }
    let mut done = 0u64;
    while done < sends {
        match net.recv_errqueue_by(&s, soon()).expect("recv_errqueue_by").expect("a report in time") {
            TxReport::ZeroCopyDone { sends: range, copied } => {
                assert!(!copied, "the card read the dma-buf itself, not a copy");
                done += range.count();
            }
            other => panic!("a report other than a zero-copy one: {other:?}"),
        }
    }
    net.shutdown(&s, Shutdown::Write).expect("shutdown");
    let _ = writeln!(io::stderr(), "near end: {LEN} bytes in {sends} devmem sends, every one reported done");
    if env::var_os("WORLDPORTS_DEVMEM_RX_REFUSED").is_some() {
        rx_refused(ifindex, &buf);
    }
}

/// With `CAP_NET_ADMIN` on a card that does not split headers, a receive bind is refused with
/// the kernel's words: a [`NetlinkRefusal`] keeping `EINVAL`.
fn rx_refused(ifindex: u32, buf: &DmaBuf<worldports::FdOf<Host>>) {
    // SAFETY: the udmabuf's memfd is written through a file and never mapped, so no reference
    // points into its memory whatever the card writes; the bind is expected to be refused.
    let bound = unsafe { Host.net().devmem_bind_rx(ifindex, &[0], buf) };
    let e = bound.map(|b| b.id()).expect_err("a card without header split refuses the bind");
    let refusal = e.get_ref().and_then(|r| r.downcast_ref::<NetlinkRefusal>()).unwrap_or_else(|| panic!("{e:?} carries no kernel words"));
    assert_eq!((worldports::errno_of(&e), refusal.errno), (Some(libc::EINVAL), libc::EINVAL), "{e}");
    let _ = writeln!(io::stderr(), "near end: the receive bind refused: {e}");
}
