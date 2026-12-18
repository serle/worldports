//! The near end of a cabled pair: the cases, run against a far end that echoes, sends and
//! counts as it is told.

use std::{
    env, fs,
    io::{self, Lines, StdinLock, Write as _},
    thread,
    time::{Duration, Instant},
};

use worldports::{CallFacts, Frames, Outgoing, Received, XdpBind, XdpMode, XdpStatistics, XdpUmemConfig, prelude::*};
use worldports_host::Host;

use super::{
    end::{BURST, CHUNKS, End, HELLO, Mode, SOON, UMEM, bind_soon, carrier, frame_len, pin, set_busy_poll, write_frame},
    times,
};
use crate::xdp::{
    lent::Pages,
    steer::{Attach, Steering},
};

/// The CPU the near end's thread stays on.
const CPU: u32 = 2;
/// How long a frame may take to come back over a link that is up.
const PATIENCE: Duration = Duration::from_secs(2);

/// Says `line` on the process's stderr, past the test harness's capture.
pub(super) fn say(line: &str) {
    let _ = writeln!(io::stderr(), "{line}");
}

/// The far end, as the near end reaches it: commands out, answers in.
pub(super) struct FarEnd {
    answers: Lines<StdinLock<'static>>,
}

impl FarEnd {
    /// Tells the far end `command`, and returns the words of its answer. A refusal is a panic.
    pub(super) fn ask(&mut self, command: &str) -> String {
        writeln!(io::stdout(), "@{command}").expect("the far end listens");
        loop {
            let line = self.answers.next().expect("the far end answers").expect("a line");
            // A line with no `@` is the far end's test harness talking.
            let Some((_, answer)) = line.rsplit_once('@') else { continue };
            match answer.strip_prefix("ok") {
                Some(words) => return words.trim().to_owned(),
                None => panic!("the far end refused `{command}`: {answer}"),
            }
        }
    }
}

/// The errno of a refusal.
fn code_of<T>(answer: &io::Result<T>) -> Option<i32> {
    answer.as_ref().err().and_then(io::Error::raw_os_error)
}

/// Asserts that the catalogue's row of `entry` lists the code `errno`.
fn catalogued(entry: &str, errno: i32) {
    let facts = CallFacts::system(entry).expect("a catalogue row");
    assert!(
        facts.codes.iter().any(|code| code.1.get() == errno),
        "{entry} answered errno {errno}, which its catalogue row does not list"
    );
}

/// Waits for the link, then for the far end's echo of a frame; returns once nothing more
/// arrives. The far end must be echoing.
pub(super) fn meet(end: &mut End, ifname: &str) {
    let deadline = Instant::now() + SOON;
    while !carrier(ifname) {
        assert!(Instant::now() < deadline, "{ifname} has no carrier {SOON:?} after its socket was bound");
        thread::sleep(Duration::from_millis(10));
    }
    loop {
        end.send([HELLO], |_| 60);
        let heard = end.hears(Duration::from_millis(50));
        end.reap();
        if heard {
            break;
        }
        assert!(Instant::now() < deadline, "no frame came back from the far end in {SOON:?}");
    }
    // The echoes of the frames sent before the link was up.
    while end.hears(Duration::from_millis(50)) {}
    end.reap();
}

/// Tells the far end to bind in `mode` and echo, binds this end the same way with 2048 chunks
/// on its fill ring, and waits until frames go round.
pub(super) fn bound(far: &mut FarEnd, ifname: &str, ifindex: u32, mode: Mode, steering: &Steering) -> End {
    let granted = far.ask(&format!("bind {}", mode.words()));
    assert_eq!(granted, format!("zc={}", u8::from(mode.zero_copy)), "the far end's mode");
    let mut end = End::bind(ifindex, 0, mode, 2048, steering).expect("a socket on queue 0");
    assert_eq!(end.give(2048), 2048);
    end.wake_rx();
    meet(&mut end, ifname);
    end
}

/// Zero-copy on a UMEM laid over memory this test mapped, in ordinary pages and in each size of
/// huge page the machine's pool has free: granted, and frames go round with every byte checked.
fn over_callers_memory(far: &mut FarEnd, ifname: &str, ifindex: u32, mode: Mode, steering: &Steering) {
    for pages in Pages::ALL {
        let map = match pages.map(CHUNKS * 4096) {
            Ok(map) => map,
            Err(reason) => {
                say(&format!("{mode:?}, a UMEM over the caller's {pages:?} pages: not run: {reason}"));
                continue;
            }
        };
        let granted_far = far.ask(&format!("bind {}", mode.words()));
        assert_eq!(granted_far, format!("zc={}", u8::from(mode.zero_copy)), "the far end's mode");
        let umem = Host.net().xdp_umem_over(map, 0, &UMEM).unwrap_or_else(|back| panic!("a UMEM over {pages:?} pages: {}", back.error));
        let mut end = End::bind_on(umem, ifindex, 0, mode, 2048, steering).expect("a socket on queue 0");
        assert_eq!(end.give(2048), 2048);
        end.wake_rx();
        meet(&mut end, ifname);
        granted(&end);
        round_trips(&mut end, 16);
        say(&format!("{mode:?}, a UMEM over the caller's {pages:?} pages: bound, and 256 frames went round"));
    }
}

/// A zero-copy socket bound on an interface with no XDP program: the bind succeeds and reports
/// zero-copy, and then the transmit kick is refused, with a code the catalogue lists.
fn trap(ifindex: u32) {
    let net = Host.net();
    let umem = net.xdp_umem(&XdpUmemConfig::default()).expect("a UMEM");
    let bind = XdpBind {
        mode: XdpMode::ZeroCopy,
        ..XdpBind::new(ifindex, 0)
    };
    let (rx, mut tx) = bind_soon(&umem, &bind).expect("a zero-copy bind with no program attached succeeds");
    assert!(rx.zero_copy() && tx.zero_copy() && net.xdp_options(&tx).expect("the options").zero_copy, "the driver granted zero-copy");
    let (mut spare, mut out) = (Frames::<1>::new(&umem), Outgoing::<1>::new(&umem));
    assert_eq!(umem.issue(&mut spare), 1);
    let mut frame = spare.pop().expect("a chunk");
    write_frame(umem.bytes_mut(&mut frame), 0, 60);
    out.push(frame, 0, 60).expect("room");
    assert_eq!(tx.transmit(&mut out), 1);
    assert!(tx.needs_kick(), "a frame on the tx ring of a socket bound with need-wakeup, never kicked, needs a kick");
    let kicked = net.xdp_kick_tx(&tx);
    let code = code_of(&kicked).unwrap_or_else(|| panic!("the kick answered {kicked:?} with no program attached, where it is refused"));
    assert!(matches!(code, libc::EINVAL | libc::ENETDOWN), "the kick with no program attached answered errno {code}");
    catalogued("net.xdp_kick_tx", code);
    thread::sleep(Duration::from_millis(20));
    let mut back = Frames::<1>::new(&umem);
    assert_eq!(tx.complete(&mut back), 0, "a frame went out of a socket whose kick was refused");
    let rx_kicked = net.xdp_kick_rx(&rx);
    if let Some(code) = code_of(&rx_kicked) {
        catalogued("net.xdp_kick_rx", code);
    }
    say(&format!(
        "zero-copy with no program attached: bound, zero-copy granted; the transmit kick is errno {code}, the receive kick {rx_kicked:?}"
    ));
}

/// Zero-copy was asked for and granted, and every read of it agrees.
fn granted(end: &End) {
    let net = Host.net();
    let (of_rx, of_tx) = (net.xdp_options(&end.rx).expect("the options"), net.xdp_options(&end.tx).expect("the options"));
    let all = end.rx.zero_copy() && end.tx.zero_copy() && of_rx.zero_copy && of_tx.zero_copy;
    assert_eq!(
        all,
        end.mode.zero_copy,
        "the mode granted: rx {}, tx {}, options {of_rx:?} {of_tx:?}",
        end.rx.zero_copy(),
        end.tx.zero_copy()
    );
    assert_eq!(end.rx.need_wakeup() && end.tx.need_wakeup(), end.mode.need_wakeup);
}

/// `rounds` bursts of 16 frames of 60 to 1500 bytes go to the far end and come back, each
/// once, in order, every byte as sent; every chunk sent comes back, and nothing is dropped.
fn round_trips(end: &mut End, rounds: u8) {
    let before = end.kicks;
    for round in 0..rounds {
        let numbers = (0..16).map(|i| round.wrapping_mul(16).wrapping_add(i) % HELLO);
        end.send(numbers.clone(), frame_len);
        let back = end.receive(16, frame_len, PATIENCE);
        assert!(
            back.iter().copied().eq(numbers.clone()),
            "round {round}: the frames came back as {back:?}, where {:?} were sent",
            numbers.collect::<Vec<_>>()
        );
        end.reap_all(16);
    }
    assert_eq!(end.spare.len(), CHUNKS - 2048, "every chunk is with the program or on the fill ring");
    let stats = Host.net().xdp_statistics(&end.rx).expect("the statistics");
    assert!(
        stats.rx_dropped == 0 && stats.rx_ring_full == 0 && stats.rx_invalid_descs == 0 && stats.tx_invalid_descs == 0,
        "counted {stats:?} after a run with no drop"
    );
    say(&format!(
        "{:?}: {} frames went round, every byte checked; kicks: tx {}, rx {}, refused {}",
        end.mode,
        u32::from(rounds) * 16,
        end.kicks.tx - before.tx,
        end.kicks.rx - before.rx,
        end.kicks.refused - before.refused
    ));
}

/// What a socket counted, read through the receive half.
fn statistics(end: &End) -> XdpStatistics {
    Host.net().xdp_statistics(&end.rx).expect("the statistics")
}

/// A socket with nothing on its fill ring receives nothing of the frames sent to it, and its
/// statistics say why; with chunks given again, and the kick the socket asks for, frames
/// arrive. The fill ring takes what fits and no more.
fn starved(far: &mut FarEnd, ifname: &str, ifindex: u32, mode: Mode, steering: &Steering) {
    let granted = far.ask(&format!("bind {}", mode.words()));
    assert_eq!(granted, format!("zc={}", u8::from(mode.zero_copy)));
    let mut end = End::bind(ifindex, 0, mode, 64, steering).expect("a socket on queue 0");
    let deadline = Instant::now() + SOON;
    while !carrier(ifname) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    // The far end's link came back with this one: give it a moment to see so.
    thread::sleep(Duration::from_millis(500));
    far.ask("send 0 8");
    thread::sleep(Duration::from_millis(100));
    let mut got = Received::<BURST>::new(&end.umem);
    assert_eq!(end.rx.receive(&mut got), 0, "frames arrived with no chunk to receive into");
    let stats = statistics(&end);
    let asks = end.rx.needs_kick();
    say(&format!(
        "{mode:?}: 8 frames sent to a socket with an empty fill ring: {stats:?}; the receive side asks for a kick: {asks}"
    ));
    if mode.zero_copy {
        // The card itself has no chunk: the frames are lost before the socket, which counts
        // the times the driver found the fill ring empty.
        assert!(
            stats.rx_fill_ring_empty_descs >= 1 && stats.rx_dropped == 0,
            "counted {stats:?} after 8 frames the card had no chunk for"
        );
    } else {
        assert!(stats.rx_dropped >= 8, "counted {stats:?} after 8 frames arrived with the fill ring empty");
    }
    // The ring's edge: 64 of 70 fit.
    assert_eq!((end.give(70), end.give(6)), (64, 0), "a fill ring of 64 takes 64 chunks, then none");
    assert_eq!(end.spare.len(), CHUNKS - 64);
    if mode.zero_copy && mode.need_wakeup {
        assert!(end.rx.needs_kick(), "a zero-copy driver that found the fill ring empty asks for a kick once it has chunks");
    }
    if end.rx.needs_kick() {
        let kicked = end.kick_rx();
        assert!(kicked.is_ok(), "the receive kick answered {kicked:?}");
    }
    thread::sleep(Duration::from_millis(100));
    far.ask("send 8 8");
    // A card may have kept some of the first eight until it had chunks: they come first.
    let arrived = end.receive(16, frame_len, Duration::from_millis(500));
    let late = arrived.len().saturating_sub(8);
    assert!(
        arrived.ends_with(&[8, 9, 10, 11, 12, 13, 14, 15]) && arrived[..late].iter().all(|n| *n < 8),
        "received {arrived:?} once the fill ring had chunks, where frames 8 to 15 were sent"
    );
    say(&format!("{mode:?}: with chunks on the fill ring, frames 8 to 15 arrived, after {late} of the first eight"));
}

/// A second socket of the UMEM, on queue 1, runs in the first one's mode; frames sent from it
/// come back to the socket on queue 0, and every chunk comes back to the program.
fn shared(end: &mut End, ifname: &str, ifindex: u32) {
    let bind = XdpBind {
        mode: if end.mode.zero_copy { XdpMode::ZeroCopy } else { XdpMode::Copy },
        need_wakeup: end.mode.need_wakeup,
        ..XdpBind::new(ifindex, 1)
    };
    let (second_rx, mut second_tx) = bind_soon(&end.umem, &bind).expect("a second socket of the UMEM, on queue 1");
    assert_eq!((second_rx.zero_copy(), second_tx.zero_copy()), (end.mode.zero_copy, end.mode.zero_copy), "a sharing socket's mode");
    assert_eq!(Host.net().xdp_options(&second_tx).expect("the options").zero_copy, end.mode.zero_copy);
    let other = XdpBind {
        mode: if end.mode.zero_copy { XdpMode::Copy } else { XdpMode::ZeroCopy },
        ..XdpBind::new(ifindex, 2)
    };
    let refused = Host.net().xdp_bind(&end.umem, &other);
    assert_eq!(
        refused.as_ref().err().map(io::Error::kind),
        Some(io::ErrorKind::InvalidInput),
        "a sharing socket asked for the other mode"
    );
    // Binding a queue restarts it: wait for the link and the far end again.
    meet(end, ifname);
    let held = end.spare.len();
    let mut out = Outgoing::<BURST>::new(&end.umem);
    for n in 0..16 {
        let mut frame = end.spare.pop().expect("a spare chunk");
        write_frame(end.umem.bytes_mut(&mut frame), n, frame_len(n));
        out.push(frame, 0, u32::try_from(frame_len(n)).expect("a frame's length")).expect("room");
    }
    assert_eq!(second_tx.transmit(&mut out), 16);
    if second_tx.needs_kick() {
        Host.net().xdp_kick_tx(&second_tx).expect("the second socket's kick");
    }
    let back = end.receive(16, frame_len, PATIENCE);
    assert!(back.iter().copied().eq(0..16), "the frames sent from queue 1's socket came back to queue 0's as {back:?}");
    let deadline = Instant::now() + PATIENCE;
    while end.spare.len() < held {
        assert!(Instant::now() < deadline, "{} of {held} chunks came back from the second socket", end.spare.len());
        if second_tx.complete(&mut *end.spare) == 0 && second_tx.needs_kick() {
            let _ = Host.net().xdp_kick_tx(&second_tx);
        }
    }
    say(&format!("{:?}: a second socket of the UMEM on queue 1 sent 16 frames, received on queue 0's", end.mode));
}

/// The receive kick answers, with and without the busy-poll options, and with them a socket
/// that only kicks and receives still gets every frame.
fn kicked_rx(end: &mut End) {
    let plain = end.kick_rx();
    assert!(plain.is_ok(), "the receive kick answered {plain:?}");
    set_busy_poll(&end.rx).expect("the busy-poll options");
    end.mode.busy_poll = true;
    let busy = end.kick_rx();
    assert!(busy.is_ok(), "the receive kick answered {busy:?} with the busy-poll options set");
    say(&format!("{:?}: the receive kick answers {plain:?}, and {busy:?} with busy-poll", end.mode));
    round_trips(end, 16);
    end.mode.busy_poll = false;
}

/// Writes `word` to the file that takes a link down or up, and waits up to `patience` until
/// this end's carrier is `up`; returns whether it is.
fn link(control: &str, word: &str, ifname: &str, up: bool, patience: Duration) -> bool {
    fs::OpenOptions::new()
        .write(true)
        .open(control)
        .and_then(|mut file| writeln!(file, "{word}"))
        .expect("the link's control takes a word");
    let deadline = Instant::now() + patience;
    while carrier(ifname) != up && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    carrier(ifname) == up
}

/// What the socket sees of a link that goes down. This port set down: both kicks are refused,
/// with a code the catalogue lists. The far end's port set down, which takes this port's
/// carrier where the card takes the physical link down with the port: whatever the kicks
/// answer is said, and is a listed code. Either way frames move again once the link is back.
fn link_down(end: &mut End, ifname: &str, control: &str) {
    for (down, up, what) in [("down", "up", "this port set down"), ("peer-down", "peer-up", "the far end's port set down")] {
        let own = down == "down";
        let lost = link(control, down, ifname, false, if own { SOON } else { Duration::from_secs(4) });
        assert!(lost || !own, "{ifname} has carrier {SOON:?} after it was set down");
        end.send([HELLO], |_| 60);
        let kicked = Host.net().xdp_kick_tx(&end.tx);
        let rx_kicked = Host.net().xdp_kick_rx(&end.rx);
        say(&format!(
            "{:?}, {what}, carrier lost: {lost}: the transmit kick answers {kicked:?}, the receive kick {rx_kicked:?}",
            end.mode
        ));
        assert!(link(control, up, ifname, true, SOON), "{ifname} has no carrier {SOON:?} after `{up}`");
        for (entry, code) in [("net.xdp_kick_tx", code_of(&kicked)), ("net.xdp_kick_rx", code_of(&rx_kicked))] {
            if let Some(code) = code {
                catalogued(entry, code);
            }
        }
        // The port's own state is what a kick answers for. A port set down refuses it. A port
        // that is up with no carrier, or whose far end is closed, is another matter, decided
        // by the mode and the driver: only a listed code is asked of it.
        assert!(!own || kicked.is_err(), "{what}: the transmit kick answered {kicked:?}");
        meet(end, ifname);
        // The frame queued while the link was down went out, or was dropped, once it was up:
        // either way its chunk came back.
        let deadline = Instant::now() + PATIENCE;
        while end.spare.len() + 2048 < CHUNKS {
            assert!(
                Instant::now() < deadline,
                "{what}: {} chunks are with the program or on the fill ring after the link came back",
                end.spare.len() + 2048
            );
            end.hears(Duration::from_millis(20));
            end.wake_tx();
            end.reap();
        }
        round_trips(end, 4);
    }
}

/// Without need-wakeup the ring's flag says nothing, so the socket must say itself whether a
/// kick is needed: a frame put on the tx ring goes out once what `needs_kick` asks for is done.
fn without_need_wakeup(end: &mut End) {
    assert!(!end.tx.need_wakeup() && !end.rx.need_wakeup());
    assert!(!end.rx.needs_kick(), "the receive side of a socket bound without need-wakeup asks for no kick");
    let asked = end.tx.needs_kick();
    let (mut worst, mut kicks) = (Duration::ZERO, end.kicks.tx);
    for n in 0..64u8 {
        // An idle wire: nothing else makes the driver look at the tx ring.
        thread::sleep(Duration::from_millis(5));
        let start = Instant::now();
        end.send([n], frame_len);
        let back = end.receive(1, frame_len, PATIENCE);
        worst = worst.max(start.elapsed());
        assert_eq!(back, [n], "frame {n} was put on the tx ring, and `needs_kick` said {asked}: it did not come back in {PATIENCE:?}");
        end.reap_all(1);
    }
    kicks = end.kicks.tx - kicks;
    say(&format!(
        "{:?}: `needs_kick` says {asked} on the transmit side; 64 single frames went round with {kicks} kicks, the slowest in {worst:?}",
        end.mode
    ));
    assert!(
        worst < Duration::from_millis(50),
        "a frame waited {worst:?} on the tx ring of an idle socket: it needed a kick, and `needs_kick` said {asked}"
    );
}

/// Runs the cases on the interface `ifname`, against the far end on this process's standard
/// input and output.
pub(super) fn near(ifname: &str) {
    pin(CPU);
    let ifindex = Host.net().if_nametoindex(ifname).expect("the near end's interface");
    let mut far = FarEnd { answers: io::stdin().lines() };
    // Before any program is attached here.
    trap(ifindex);
    let steering = Steering::attach(ifindex, Attach::Native).expect("a program attached in native mode");
    let wake = |zero_copy| Mode {
        zero_copy,
        need_wakeup: true,
        busy_poll: false,
    };
    for zero_copy in [true, false] {
        let mut end = bound(&mut far, ifname, ifindex, wake(zero_copy), &steering);
        granted(&end);
        round_trips(&mut end, 64);
        shared(&mut end, ifname, ifindex);
        kicked_rx(&mut end);
        match env::var("WORLDPORTS_XDP_PAIR_LINK") {
            Ok(control) => link_down(&mut end, ifname, &control),
            Err(_) => say("the link is not taken down: WORLDPORTS_XDP_PAIR_LINK is not set"),
        }
        drop(end);
        starved(&mut far, ifname, ifindex, wake(zero_copy), &steering);
    }
    for zero_copy in [true, false] {
        let mode = Mode {
            zero_copy,
            need_wakeup: false,
            busy_poll: false,
        };
        let mut end = bound(&mut far, ifname, ifindex, mode, &steering);
        granted(&end);
        without_need_wakeup(&mut end);
        round_trips(&mut end, 16);
    }
    over_callers_memory(&mut far, ifname, ifindex, wake(true), &steering);
    if env::var_os("WORLDPORTS_XDP_TIMES").is_some() {
        times::times(&mut far, ifname, ifindex, &steering);
    }
    far.ask("unbind");
}
