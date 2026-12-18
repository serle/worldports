//! `AF_XDP` on a real card: the link cases again, and the zero-copy ones, over two ports cabled
//! to each other, each in its own network namespace.
//!
//! One process cannot hold both ports, so each end is a process of its own. The test runs
//! itself twice: `WORLDPORTS_XDP_PAIR_RUN` and `WORLDPORTS_XDP_PAIR_PEER_RUN` are each a
//! command that runs its arguments at one end, with `CAP_NET_RAW`, `CAP_NET_ADMIN` and
//! `CAP_BPF`, and with `WORLDPORTS_XDP_PAIR_IF` set to that end's interface. The first is the
//! near end, which runs the cases; the second is the far end, which echoes, sends and counts
//! frames as the near end tells it through a pipe ([`far`]). With neither variable the test
//! says it is skipped.
//!
//! The near end's command may also set `WORLDPORTS_XDP_PAIR_LINK` to a file that takes one word
//! a line, `down`, `up`, `peer-down` or `peer-up`, and takes that end's link, or its peer's,
//! down or up; without it the link-down case is not run. `WORLDPORTS_XDP_TIMES` adds the
//! timings.
//!
//! The cases' frames are no IP packets, so the card has nothing to spread them by and they
//! arrive on queue 0: the sockets that receive are bound there, and no flow rule is needed.

mod end;
mod far;
mod near;
mod times;

use std::{
    env,
    io::{self, Write as _},
    process::{Command, Stdio},
};

/// The test's name, as the harness takes it.
const TEST: &str = "xdp_pair::the_xdp_cases_pass_over_a_cabled_pair";

/// Starts this test again under the command `run`, as the end `role`.
fn end_under(run: &str, role: &str) -> Command {
    let mut words = run.split_whitespace();
    let mut command = Command::new(words.next().expect("a command"));
    // The command gives its own environment: what this test says to itself is said past it.
    command.args(words).args(["env", &format!("WORLDPORTS_XDP_PAIR_ROLE={role}")]);
    if env::var_os("WORLDPORTS_XDP_TIMES").is_some() {
        command.arg("WORLDPORTS_XDP_TIMES=1");
    }
    command.arg(env::current_exe().expect("this test binary")).args(["--exact", TEST, "--nocapture", "--test-threads", "1"]);
    command
}

/// The cases pass on a real card: zero-copy is granted and moves every byte, the kicks answer
/// as the catalogue says, a starved socket counts its drops, and a link that goes down is seen.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_xdp_cases_pass_over_a_cabled_pair() {
    if let Ok(ifname) = env::var("WORLDPORTS_XDP_PAIR_IF") {
        match env::var("WORLDPORTS_XDP_PAIR_ROLE").as_deref() {
            Ok("far") => far::far(&ifname),
            _ => near::near(&ifname),
        }
        return;
    }
    let (Ok(near), Ok(far)) = (env::var("WORLDPORTS_XDP_PAIR_RUN"), env::var("WORLDPORTS_XDP_PAIR_PEER_RUN")) else {
        // Straight to the process's stderr, past the test harness's capture, so the skip shows.
        let _ = writeln!(io::stderr(), "skipped {TEST}: set WORLDPORTS_XDP_PAIR_RUN and WORLDPORTS_XDP_PAIR_PEER_RUN");
        return;
    };
    // The far end's input is the near end's output, and the other way round.
    let mut far = end_under(&far, "far").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("the far end starts");
    let (to_far, from_far) = (far.stdin.take().expect("piped"), far.stdout.take().expect("piped"));
    let near = end_under(&near, "near").stdin(from_far).stdout(to_far).status().expect("the near end starts");
    // The near end's exit closed the far end's input, which ends it.
    let far = far.wait().expect("the far end ends");
    assert!(near.success() && far.success(), "the near end: {near}; the far end: {far}");
}
