//! The timings of a cabled pair: one frame there and back, and frames a second one way.

use std::time::{Duration, Instant};

use worldports::{Outgoing, Received, prelude::*};

use super::{
    end::{BURST, End, Mode, frame_number, write_frame},
    near::{FarEnd, bound, say},
};
use crate::xdp::steer::Steering;

/// The round trips timed, after the ones that warm the path.
const ROUNDS: usize = 20_000;
/// The round trips before the timed ones.
const WARM: usize = 1000;
/// The length of a timed frame.
const LEN: usize = 64;

/// Times a frame of 64 bytes from this end to the far end and back, one at a time, spinning,
/// and says the median and the 99th percentile.
fn round_trip(end: &mut End) {
    let (mut out, mut got, mut nanos, mut lost) = (Outgoing::<1>::new(&end.umem), Received::<BURST>::new(&end.umem), Vec::with_capacity(ROUNDS), 0u32);
    let before = end.kicks;
    for round in 0..ROUNDS + WARM {
        if end.spare.len() < BURST {
            end.reap_all(BURST);
        }
        let mut frame = end.spare.pop().expect("a spare chunk");
        write_frame(end.umem.bytes_mut(&mut frame), 0, LEN);
        out.push(frame, 0, 64).expect("room");
        let (start, mut spins, mut back) = (Instant::now(), 0u32, false);
        end.transmit(&mut out);
        end.wake_tx();
        let took = loop {
            end.wake_rx();
            let arrived = end.rx.receive(&mut got);
            if arrived != 0 {
                let took = start.elapsed();
                while let Some(frame) = got.pop() {
                    back |= frame_number(frame.bytes(&end.umem)).is_some();
                    let _ = end.spare.push(frame.into_frame());
                }
                end.give(arrived);
                if back {
                    break Some(took);
                }
            }
            spins = spins.wrapping_add(1);
            if spins.is_multiple_of(1 << 16) && start.elapsed() > Duration::from_millis(200) {
                break None;
            }
        };
        end.reap();
        match took {
            Some(took) if round >= WARM => nanos.push(took.as_nanos()),
            Some(_) => {}
            None => lost += 1,
        }
    }
    nanos.sort_unstable();
    let at = |part: usize| nanos.get(nanos.len() * part / 100).copied().unwrap_or(0);
    say(&format!(
        "round trip, {LEN} bytes, {:?}: {} timed, {lost} lost; median {} ns, p99 {} ns, min {} ns, max {} ns; kicks: tx {}, rx {}",
        end.mode,
        nanos.len(),
        at(50),
        at(99),
        nanos.first().copied().unwrap_or(0),
        nanos.last().copied().unwrap_or(0),
        end.kicks.tx - before.tx,
        end.kicks.rx - before.rx
    ));
}

/// Sends frames of 64 bytes as fast as the socket takes them for `time`, to a far end that
/// counts them, and says the frames a second each end saw.
fn one_way(end: &mut End, far: &mut FarEnd, time: Duration) {
    far.ask("sink");
    let mut template = [0u8; LEN];
    write_frame(&mut template, 0, LEN);
    let (mut out, mut sent, before) = (Outgoing::<BURST>::new(&end.umem), 0u64, end.kicks);
    let start = Instant::now();
    let mut turns = 0u64;
    while start.elapsed() < time {
        turns += 1;
        end.reap();
        while out.room() > 0 {
            let Some(mut frame) = end.spare.pop() else { break };
            end.umem.bytes_mut(&mut frame)[..LEN].copy_from_slice(&template);
            let _ = out.push(frame, 0, 64);
        }
        sent += end.transmit(&mut out) as u64;
        end.wake_tx();
    }
    let took = start.elapsed();
    // What is still on the tx ring goes out; what is in `out` never left.
    let deadline = Instant::now() + Duration::from_secs(1);
    while end.spare.len() + out.len() + 2048 < super::end::CHUNKS && Instant::now() < deadline {
        end.wake_tx();
        end.reap();
    }
    while let Some(frame) = out.pop() {
        let _ = end.spare.push(frame);
    }
    std::thread::sleep(Duration::from_millis(300));
    let counted = far.ask("count");
    let mut words = counted.split_whitespace().map(|word| word.parse::<u64>().unwrap_or(0));
    let (frames, nanos, far_kicks) = (words.next().unwrap_or(0), words.next().unwrap_or(0), words.next().unwrap_or(0));
    far.ask("echo");
    #[expect(clippy::cast_precision_loss, reason = "a rate for a person to read")]
    let (sent_rate, received_rate) = (sent as f64 / took.as_secs_f64(), frames as f64 * 1e9 / nanos.max(1) as f64);
    say(&format!(
        "one way, {LEN} bytes, {:?}: {turns} turns; sent {sent} in {took:?} = {sent_rate:.0} frames/s; the far end counted {frames} = {received_rate:.0} frames/s, with {far_kicks} receive kicks since its bind; kicks: tx {} ({} not yet)",
        end.mode,
        end.kicks.tx - before.tx,
        end.kicks.tx_not_yet - before.tx_not_yet
    ));
}

/// Times the pair in copy and zero-copy mode, with and without busy-poll.
pub(super) fn times(far: &mut FarEnd, ifname: &str, ifindex: u32, steering: &Steering) {
    for (zero_copy, busy_poll) in [(false, false), (false, true), (true, false), (true, true)] {
        let mode = Mode {
            zero_copy,
            need_wakeup: true,
            busy_poll,
        };
        let mut end = bound(far, ifname, ifindex, mode, steering);
        round_trip(&mut end);
        one_way(&mut end, far, Duration::from_secs(5));
    }
}
