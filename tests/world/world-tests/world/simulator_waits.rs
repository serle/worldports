//! The simulator-only cases about waits and spins, checked as `simulator_cases` checks the rest:
//! each program that ends on real threads runs for real, a run that cannot end there is answered
//! from a script, and each case refuses a run that ended another way.
//!
//! Doors: the seam (`Simulator::run`, `replay`), `threads.lock`, `threads.lock_by`,
//! `threads.barrier_wait_by`, `threads.park_by`, `threads.unpark`, `threads.spin_hint`,
//! `clock.sleep_by`, `random.next_u64`, `net.unix_stream_pair`, `net.recv_by`, `net.send`.

use worldports::conformance::{self, Breach, Simulator};

use crate::{
    simulator::{Ends, Unscheduled},
    simulator_cases::{Conforming, Script, Scripted, finished, refused},
};

/// Asserts that `case` passes a simulator that runs its program for real, and refuses a run
/// that finished with another output.
#[track_caller]
fn runs_for_real(case: fn(&Conforming) -> Result<(), Breach>, other: fn(&Ends) -> Result<(), Breach>) {
    let answer = case(&Conforming::new(|_| None));
    assert!(answer.is_ok(), "{answer:?}");
    refused(&other(&Ends(finished("SPX"))), "Simulator::run", "not Finished with output");
}

/// Writes a test that runs `$case`'s program for real.
macro_rules! real {
    ($($(#[$doors:meta])* $test:ident: $case:ident;)*) => {$(
        $(#[$doors])*
        #[test]
        #[cfg_attr(miri, ignore = "real threads")]
        fn $test() {
            runs_for_real(conformance::$case, conformance::$case);
        }
    )*};
}

real! {
    /// Doors: `threads.lock_by`, `threads.barrier_wait_by`, `clock.sleep_by`, `random.next_u64`.
    threads_sim_cycle_backoff_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_cycle_backoff;
    /// Doors: `threads.park_by`, `threads.unpark`.
    threads_sim_lost_wake_timeout_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_lost_wake_timeout;
    /// Doors: `threads.spin_hint`.
    threads_sim_spin_fair_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_spin_fair;
    /// Doors: none of a part's: a world atomic's `Display`.
    threads_sim_blocked_outside_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_blocked_outside;
    /// Doors: `net.unix_stream_pair`, `net.recv_by`, `net.send`, `clock.sleep_by`.
    threads_sim_event_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_event;
    /// Doors: `threads.spin_hint`, `threads.park_by`, `threads.unpark`.
    threads_sim_handshake_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_handshake;
    /// Doors: `threads.spin_hint`, `clock.sleep_by`.
    threads_sim_tas_spinner_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_tas_spinner;
    /// Doors: `threads.lock`, `threads.lock_by`, `threads.park_by`, `threads.unpark`.
    threads_sim_second_look_passes_a_conforming_simulator_and_refuses_the_rest: threads_sim_second_look;
}

fn livelock_script(input: &str) -> Option<Scripted> {
    match input {
        "spin" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("spin-a", "threads.spin_hint"), ("spin-b", "atomic.load")])),
        _ => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("loader", "atomic.load")])),
    }
}

/// Doors: none of a part's: the run's report. Both programs are scripted.
#[test]
fn threads_sim_livelock_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::threads_sim_livelock(&Conforming::new(livelock_script));
    assert!(answer.is_ok(), "{answer:?}");
    let one_spinner: Script = |input| match input {
        "spin" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("spin-a", "threads.spin_hint")])),
        _ => livelock_script(input),
    };
    refused(
        &conformance::threads_sim_livelock(&Conforming::new(one_spinner)),
        "Simulator::run",
        "naming [\"main\", \"spin-a\", \"spin-b\"]",
    );
    let no_call: Script = |input| match input {
        "load" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("loader", "")])),
        _ => livelock_script(input),
    };
    refused(&conformance::threads_sim_livelock(&Conforming::new(no_call)), "Simulator::run", "the call each is in");
    refused(&conformance::threads_sim_livelock(&Ends(finished("SPX"))), "Simulator::run", "not Stopped");
}

/// Doors: none of a part's: a child started with std. The run with no trap runs `true`.
#[test]
#[cfg_attr(miri, ignore = "real threads and a child process")]
fn threads_sim_fork_refused_passes_a_conforming_simulator_and_refuses_the_rest() {
    let trapped: Script = |_| Some(Scripted::Stopped(&[("main", "threads.join_by"), ("forker", "trap.clone3")]));
    let answer = conformance::threads_sim_fork_refused(&Conforming::new(trapped));
    assert!(answer.is_ok(), "{answer:?}");
    let in_the_world: Script = |_| Some(Scripted::Stopped(&[("main", "threads.join_by"), ("forker", "threads.spawn")]));
    refused(&conformance::threads_sim_fork_refused(&Conforming::new(in_the_world)), "Simulator::run", "`forker` in a `trap.` call");
    assert!(!Unscheduled.report_within().is_zero());
    refused(&conformance::threads_sim_fork_refused(&Unscheduled), "Simulator::run", "Stopped with `forker`");
}
