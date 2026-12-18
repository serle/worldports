//! Conformance of the network's message calls (one message with its metadata, a batch, a
//! transmit stamp from the error queue) and of its name lookups.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    panic,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use worldports::{AsSocket, Ecn, Forked, LookupOf, RecvMsg, SendFlags, SendMeta, SendMsg, SockOpt, Timestamp, TimestampFlags, TxReport, World, prelude::*};
use worldports_host::Host;

use crate::net::{ip, soon};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// A datagram to `to` from the loopback address, marked ECN-capable.
fn quote(bytes: &[u8], to: SocketAddr) -> SendMsg<'_> {
    SendMsg {
        bytes,
        meta: SendMeta {
            to: Some(to),
            src: Some(LOOPBACK),
            ecn: Ecn::Ect0,
            segment: None,
            ..SendMeta::default()
        },
    }
}

/// UDP messages over the loopback: metadata both ways, a receive stamp and a transmit stamp, a
/// cut datagram, GSO segments, and batches.
pub(crate) fn messages<W: World>(w: &W) -> Vec<String> {
    let (net, by) = (w.net(), soon(w));
    let mut out = Vec::new();
    let any: SocketAddr = "127.0.0.1:0".parse().expect("an address");
    let rx_opts = [
        SockOpt::PktInfo(true),
        SockOpt::RecvTos(true),
        SockOpt::Timestamping(TimestampFlags::RX_SOFTWARE | TimestampFlags::SOFTWARE),
    ];
    let rx = net.udp_bind(any, &rx_opts).expect("udp_bind");
    let tx_stamps = TimestampFlags::TX_SOFTWARE | TimestampFlags::SOFTWARE | TimestampFlags::OPT_ID | TimestampFlags::OPT_TSONLY;
    let tx = net.udp_bind(any, &[SockOpt::Timestamping(tx_stamps)]).expect("udp_bind");
    let (to, from) = (ip(&net.local_addr(&rx).expect("rx")), ip(&net.local_addr(&tx).expect("tx")));

    let mut buf = [0u8; 64];
    out.push(format!("recv_msg with nothing {:?}", net.recv_msg(&rx, &mut RecvMsg::new(&mut buf))));
    out.push(format!("recv_errqueue with nothing {:?}", net.recv_errqueue(&tx)));
    out.push(format!("send_msg {:?}", net.send_msg(&tx, &quote(b"SPX 5912.25", to))));
    let mut m = RecvMsg::new(&mut buf);
    out.push(format!("recv_msg_by {:?}", net.recv_msg_by(&rx, &mut m, by)));
    let meta = m.meta;
    out.push(format!(
        "from the sender {}, to {:?}, {:?}, stamped {}, cut {}",
        meta.from == Some(from),
        meta.dst,
        meta.ecn,
        meta.software_stamp.is_some(),
        meta.truncated
    ));
    let Some(TxReport::Stamp(sent)) = net.recv_errqueue_by(&tx, by).expect("recv_errqueue_by") else {
        panic!("a stamp in time")
    };
    out.push(format!("transmit stamp {:?} stamped {}", sent.id, sent.software.is_some()));

    net.send_msg(&tx, &quote(b"SPX 5912.25", to)).expect("send_msg");
    let mut small = [0u8; 4];
    let mut m = RecvMsg::new(&mut small);
    out.push(format!("into 4 bytes {:?} cut {}", net.recv_msg_by(&rx, &mut m, by), m.meta.truncated));

    let mut gso = quote(&[7; 3000], to);
    gso.meta.segment = Some(1000);
    out.push(format!("GSO {:?}", net.send_msg(&tx, &gso)));
    out.push(format!("as segments {:?}", received(w, &rx, by)));

    let batch = [quote(b"bid", to), quote(b"ask", to), quote(b"last", to)];
    out.push(format!("send_batch {:?}", net.send_batch(&tx, &batch)));
    out.push(format!("recv_batch {:?}", received(w, &rx, by)));

    let zc = net.udp_bind(any, &[SockOpt::ZeroCopy(true)]).expect("udp_bind");
    let mut zero_copy = quote(b"SPX 4500P", to);
    zero_copy.meta.flags = SendFlags::ZEROCOPY;
    out.push(format!("zero-copy {:?}", net.send_msg(&zc, &zero_copy)));
    out.push(format!("done {:?}", net.recv_errqueue_by(&zc, by)));
    let mixed = [zero_copy, quote(b"ask", to)];
    out.push(format!("mixed batch {:?}", net.send_batch(&zc, &mixed).map_err(|e| e.kind())));
    out
}

/// A batch receive into four buffers once something has arrived: each message's length.
fn received<W: World>(w: &W, rx: &(impl AsSocket<W::Net> + ?Sized), by: Timestamp) -> io::Result<Option<Vec<usize>>> {
    let mut bufs = [[0u8; 2048]; 4];
    let mut msgs: Vec<RecvMsg<'_>> = bufs.iter_mut().map(|b| RecvMsg::new(b)).collect();
    let n = w.net().recv_batch_by(rx, &mut msgs, by)?;
    Ok(n.map(|n| msgs[..n].iter().map(|m| m.meta.len).collect()))
}

/// Name lookups: a number, `localhost`, and a deadline already passed.
pub(crate) fn names<W: World>(w: &W) -> Vec<String> {
    let (net, by) = (w.net(), soon(w));
    let numeric = net.resolve_by("127.0.0.1", 5912, by);
    let local = net
        .resolve_by("localhost", 5912, by)
        .map(|a| a.is_some_and(|a| a.contains(&"127.0.0.1:5912".parse().expect("an address"))));
    let passed = net.resolve_by("localhost", 5912, w.clock().now());
    let lookup = net.resolve_start("127.0.0.1", 5912).expect("a lookup");
    let started = loop {
        match net.resolve(&lookup) {
            Ok(None) if w.clock().now() < by => w.clock().sleep_by(w.clock().now() + Duration::from_millis(1)),
            answer => break answer,
        }
    };
    vec![
        format!("numeric {numeric:?}"),
        format!("localhost {local:?}"),
        format!("past its deadline {passed:?}"),
        format!("started {started:?}"),
    ]
}

/// Doors: `net.send_msg`, `net.recv_msg`, `net.send_batch`, `net.recv_batch`,
/// `net.recv_errqueue` and their `_by` forms.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn messages_carry_their_metadata() {
    let host = messages(&Host);
    for expected in [
        "recv_msg with nothing Ok(None)",
        "recv_errqueue with nothing Ok(None)",
        "send_msg Ok(Some(11))",
        "recv_msg_by Ok(Some(11))",
        "from the sender true, to Some(127.0.0.1), Ect0, stamped true, cut false",
        "transmit stamp Some(0) stamped true",
        "into 4 bytes Ok(Some(4)) cut true",
        "GSO Ok(Some(3000))",
        "as segments Ok(Some([1000, 1000, 1000]))",
        "send_batch Ok(Some(3))",
        "recv_batch Ok(Some([3, 3, 4]))",
        "zero-copy Ok(Some(9))",
        "done Ok(Some(ZeroCopyDone { sends: ZeroCopySends { first: 0, last: 0 }, copied: true }))",
        "mixed batch Err(InvalidInput)",
    ] {
        assert!(host.contains(&expected.to_owned()), "{expected}: {host:?}");
    }
}

/// Doors: `net.resolve_by`, `net.stats`.
#[test]
#[cfg_attr(miri, ignore = "the system resolver")]
fn names_resolve_and_free_their_lookups() {
    let host = names(&Host);
    assert_eq!(
        host,
        [
            "numeric Ok(Some([127.0.0.1:5912]))",
            "localhost Ok(true)",
            "past its deadline Ok(None)",
            "started Ok(Some([127.0.0.1:5912]))"
        ]
    );
    let unknown = Host.net().resolve_by("no-such-host.invalid", 5912, soon(&Host)).map_err(|e| e.kind());
    assert_eq!(unknown, Err(io::ErrorKind::NotFound));
    let started = Instant::now();
    while Host.net().stats().resolve_leaks != 0 {
        assert!(started.elapsed() < Duration::from_secs(2), "an ended lookup was never freed");
        thread::yield_now();
    }
}

/// Runs `child` in a forked child and answers whether it returned `true` and exited 0: a panic
/// in the child, or any other end, reads as `false`.
pub(crate) fn in_a_child(child: fn() -> bool) -> bool {
    // SAFETY: the child runs `child` and exits with `_exit`, running no destructor of the
    // parent's state; glibc's `malloc` has its own fork handlers.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork");
    if pid == 0 {
        // The child's only thread is the test's: a panic left to unwind would reach libtest's
        // catch, which ends that thread and the process with status 0.
        let code = match panic::catch_unwind(child) {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(_) => 2,
        };
        // SAFETY: ends the child at once.
        unsafe { libc::_exit(code) };
    }
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid);
    libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
}

/// A child that panics reads as a failure, not a pass.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_panicking_forked_child_reads_as_failure() {
    if !crate::alone() {
        return;
    }
    assert!(!in_a_child(|| panic!("in the child")));
    assert!(!in_a_child(|| false));
    assert!(in_a_child(|| true));
}

/// The lookup the parent of [`a_lookup_after_fork_is_refused`]'s child started.
static STARTED: OnceLock<LookupOf<Host>> = OnceLock::new();

/// In a child forked from a process that has looked a name up, a lookup answers `Forked` at once.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_lookup_after_fork_is_refused() {
    if !crate::alone() {
        return;
    }
    Host.net().resolve_by("127.0.0.1", 1, soon(&Host)).expect("a lookup in the parent");
    let _ = STARTED.set(Host.net().resolve_start("127.0.0.1", 1).expect("a lookup in the parent"));
    assert!(in_a_child(|| {
        let asked = Host.net().resolve(STARTED.get().expect("set above")).map(drop);
        let begun = Host.net().resolve_start("127.0.0.1", 1).map(drop);
        let waited = Host.net().resolve_by("127.0.0.1", 1, soon(&Host)).map(drop);
        [asked, begun, waited]
            .iter()
            .all(|answer| answer.as_ref().is_err_and(|e| e.get_ref().is_some_and(|e| e.is::<Forked>())))
    }));
}

/// A child of a process that never looked a name up looks names up.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_lookup_in_a_child_of_a_process_that_never_resolved_runs() {
    if !crate::alone() {
        return;
    }
    assert!(in_a_child(|| Host.net().resolve_by("127.0.0.1", 1, soon(&Host)).is_ok_and(|a| a.is_some())));
}
