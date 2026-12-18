//! `AF_XDP` on the real kernel: the listed cases, without a link and over one.
//!
//! The cases that move frames need `CAP_NET_RAW`, `CAP_NET_ADMIN` and `CAP_BPF`, and two ends
//! of a link nothing else uses. They run when `WORLDPORTS_XDP_IF` and `WORLDPORTS_XDP_PEER`
//! name the two ends. Without them, `WORLDPORTS_XDP_RUN` is a command that runs its arguments
//! with the capabilities and the two variables set, and the test runs itself again under it;
//! with neither, the test says it is skipped. The XDP program that steers a queue to a socket
//! is five instructions, loaded here with the `bpf` system call.
//!
//! Doors: `Net::xdp_*`, `conformance::XdpLink`, `Served::xdp_link`.

pub(crate) mod lent;
mod over;
pub(crate) mod steer;

use std::{
    any::Any,
    cell::RefCell,
    env,
    ffi::CString,
    io::{self, Write as _},
    mem,
    os::fd::AsRawFd,
    process::Command,
    time::Instant,
};

use worldports::{
    Frames, Outgoing, Received, XdpBind, XdpUmemConfig,
    conformance::{ListedCase, NotRun, Outcome, Served, XdpLink},
    prelude::*,
};
use worldports_host::{Host, LibcXdpRx, LibcXdpTx};

use self::steer::{Steering, steer};
use crate::unserved::{self, Unserving};

/// The cases that take only the world, and the ones that take a link.
const PLAIN: [&str; 3] = ["xdp_umem_issues_once", "xdp_umem_over_takes_the_mapping", "xdp_reads_need_xdp_socket"];
const ON_LINK: [&str; 7] = [
    "xdp_round_trip",
    "xdp_drop_counted",
    "xdp_shared_umem",
    "xdp_link_down",
    "xdp_fill_ring_full",
    "xdp_queue_bound",
    "xdp_booked_parts",
];

/// Brings the interface `ifindex` up or down (`SIOCSIFFLAGS`).
fn set_up(ifindex: u32, up: bool) -> io::Result<()> {
    // SAFETY: an all-zero `ifreq` is valid: integers and a union of them.
    let mut request: libc::ifreq = unsafe { mem::zeroed() };
    // SAFETY: `ifr_name` is `IF_NAMESIZE` writable bytes, what `if_indextoname` fills.
    if unsafe { libc::if_indextoname(ifindex, request.ifr_name.as_mut_ptr()) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
    /// `IFF_UP`, as the 16-bit flags of an `ifreq` hold it.
    const UP: i16 = 1;
    // SAFETY: `request` is a live `ifreq` naming the interface, which the request reads and
    // writes its flags into.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFFLAGS, &raw mut request) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `SIOCGIFFLAGS` just wrote the flags: the union holds them.
    let flags = unsafe { request.ifr_ifru.ifru_flags };
    request.ifr_ifru.ifru_flags = if up { flags | UP } else { flags & !UP };
    // SAFETY: `request` is a live `ifreq` naming the interface and holding its new flags.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS, &raw const request) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The index of the interface the variable `name` names, if it is set.
fn interface(name: &str) -> Option<u32> {
    let ifname = CString::new(env::var(name).ok()?).expect("an interface name");
    // SAFETY: `ifname` is a NUL-terminated string, live for the call.
    let index = unsafe { libc::if_nametoindex(ifname.as_ptr()) };
    assert_ne!(index, 0, "{name} names no interface: {ifname:?}");
    Some(index)
}

/// Runs this test again under the command `run`, which gives it the capabilities and the link.
fn again_under(run: &str, test: &str) {
    let mut words = run.split_whitespace();
    // The command gives its own environment: whether to time the link is said past it.
    let times = env::var_os("WORLDPORTS_XDP_TIMES").map(|_| ["env", "WORLDPORTS_XDP_TIMES=1"]);
    let status = Command::new(words.next().expect("a command"))
        .args(words)
        .args(times.iter().flatten())
        .arg(env::current_exe().expect("this test binary"))
        .args(["--exact", test, "--nocapture", "--test-threads", "1"])
        .env_remove("WORLDPORTS_XDP_RUN")
        .status()
        .expect("the command starts");
    assert!(status.success(), "{test} under `{run}`: {status}");
}

/// The cases that take only the world pass on `Host`: with the capability, by making a UMEM;
/// without it, by being refused as the catalogue says. The ones that take a link are not run
/// without one.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_xdp_cases_without_a_link_pass_and_the_rest_wait_for_one() {
    let served = Served::everything();
    for name in PLAIN {
        let case = ListedCase::<Host>::named(name).expect("a listed case");
        let outcome = served.outcome(&Host, &case);
        assert!(matches!(outcome, Outcome::Passed), "{name}: {outcome}");
    }
    for name in ON_LINK {
        let case = ListedCase::<Host>::named(name).expect("a listed case");
        assert!(matches!(served.outcome(&Host, &case), Outcome::NotRun(NotRun::NoXdpLink)), "{name} ran with no link");
    }
}

/// Without `CAP_NET_RAW` the UMEM is refused with `EPERM`, before any memory is mapped.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_umem_without_the_capability_is_eperm() {
    if interface("WORLDPORTS_XDP_IF").is_some() {
        return;
    }
    match Host.net().xdp_umem(&XdpUmemConfig::default()) {
        Err(e) => assert_eq!(e.raw_os_error(), Some(libc::EPERM)),
        // A test process that holds the capability makes the UMEM.
        Ok(umem) => assert_eq!(umem.chunks(), 4096),
    }
}

/// Every listed case passes over a link, with the frames steered by a program loaded here.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_xdp_cases_pass_over_a_link() {
    const TEST: &str = "xdp::the_xdp_cases_pass_over_a_link";
    let (Some(ifindex), Some(peer)) = (interface("WORLDPORTS_XDP_IF"), interface("WORLDPORTS_XDP_PEER")) else {
        match env::var("WORLDPORTS_XDP_RUN") {
            Ok(run) => again_under(&run, TEST),
            // Straight to the process's stderr, past the test harness's capture, so the skip shows.
            Err(_) => drop(writeln!(io::stderr(), "skipped {TEST}: set WORLDPORTS_XDP_RUN, or WORLDPORTS_XDP_IF and WORLDPORTS_XDP_PEER")),
        }
        return;
    };
    let steered: RefCell<Vec<Steering>> = RefCell::new(Vec::new());
    let steer_to = |ifindex: u32, queue: u32, rx: &dyn Any| {
        let rx: &LibcXdpRx = rx.downcast_ref().expect("Host's receive half");
        steered.borrow_mut().push(steer(ifindex, queue, rx)?);
        Ok(())
    };
    let mut served = Served::everything();
    served.xdp_link = Some(XdpLink {
        ifindex,
        peer,
        steer: &steer_to,
        set_up: &set_up,
    });
    for name in PLAIN.into_iter().chain(ON_LINK) {
        let case = ListedCase::<Host>::named(name).expect("a listed case");
        let outcome = served.outcome(&Host, &case);
        steered.borrow_mut().clear();
        assert!(matches!(outcome, Outcome::Passed), "{name}: {outcome}");
        let _ = writeln!(io::stderr(), "{name}: {outcome}");
    }
    // Each case over a link again, on a kernel that notes its calls and leaves each unserved in
    // turn: what the list says the case requires and exercises is what it does.
    for name in ON_LINK {
        let steer_to = |ifindex: u32, queue: u32, rx: &dyn Any| {
            let rx: &LibcXdpRx<Unserving> = rx.downcast_ref().expect("the audited world's receive half");
            steered.borrow_mut().push(steer(ifindex, queue, rx)?);
            Ok(())
        };
        let given = Served {
            xdp_link: Some(XdpLink {
                ifindex,
                peer,
                steer: &steer_to,
                set_up: &set_up,
            }),
            ..Served::everything()
        };
        unserved::audit(name, &[], unserved::world, |w| {
            steered.borrow_mut().clear();
            let answer = unserved::listed(name, &given, w);
            steered.borrow_mut().clear();
            answer
        });
        let _ = writeln!(io::stderr(), "{name}: requires and exercises what the list says");
    }
    over::over_a_link(ifindex, peer);
    if env::var_os("WORLDPORTS_XDP_TIMES").is_some() {
        times(ifindex, peer);
    }
}

/// A receive burst of `Host`'s socket, kept as one function so its machine code can be read:
/// it holds no call.
#[inline(never)]
fn receive_burst(rx: &mut LibcXdpRx, got: &mut Received<64>) -> usize {
    rx.receive(got)
}

/// A transmit burst of `Host`'s socket, as [`receive_burst`].
#[inline(never)]
fn transmit_burst(tx: &mut LibcXdpTx, out: &mut Outgoing<64>) -> usize {
    tx.transmit(out)
}

/// Times one frame from the socket on `peer` to the one on `ifindex`, spinning, and prints the
/// median and the 99th percentile.
fn times(ifindex: u32, peer: u32) {
    const ROUNDS: usize = 20_000;
    let net = Host.net();
    let umem = net.xdp_umem(&XdpUmemConfig::default()).expect("a UMEM");
    let bind = |ifindex| loop {
        match net.xdp_bind(&umem, &XdpBind::new(ifindex, 0)) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => std::thread::sleep(std::time::Duration::from_millis(2)),
            answer => break answer.expect("a bound socket"),
        }
    };
    let ((mut rx, _a_tx), (_b_rx, mut tx)) = (bind(ifindex), bind(peer));
    let _steered = steer(ifindex, 0, &rx).expect("steered");
    let (mut spare, mut one, mut out, mut got) = (Frames::<64>::new(&umem), Frames::<1>::new(&umem), Outgoing::<64>::new(&umem), Received::<64>::new(&umem));
    assert_eq!(umem.issue(&mut spare), 64);
    let mut nanos = Vec::with_capacity(ROUNDS);
    for round in 0..ROUNDS + 1000 {
        one.push(spare.pop().expect("a chunk")).expect("room");
        assert_eq!(rx.fill(&mut one), 1);
        let mut frame = spare.pop().expect("a chunk");
        let bytes = umem.bytes_mut(&mut frame);
        bytes[..12].fill(0xff);
        bytes[12..14].copy_from_slice(&[0x88, 0xb5]);
        out.push(frame, 0, 64).expect("room");
        let start = Instant::now();
        assert_eq!(transmit_burst(&mut tx, &mut out), 1);
        if tx.needs_kick() {
            net.xdp_kick_tx(&tx).expect("kicked");
        }
        while receive_burst(&mut rx, &mut got) == 0 {
            if rx.needs_kick() {
                net.xdp_kick_rx(&rx).expect("kicked");
            }
        }
        let took = start.elapsed();
        if round >= 1000 {
            nanos.push(took.as_nanos());
        }
        spare.push(got.pop().expect("the frame").into_frame()).expect("room");
        while tx.complete(&mut spare) == 0 {}
    }
    nanos.sort_unstable();
    let _ = writeln!(
        io::stderr(),
        "one frame over the link, {ROUNDS} rounds: median {} ns, p99 {} ns",
        nanos[ROUNDS / 2],
        nanos[ROUNDS * 99 / 100]
    );
}
