//! The simulator-only cases checked against a simulator that answers as a conforming one would:
//! each program that can end on real threads runs on `Unscheduled`, once per seed and input, and
//! the answer is kept so that a second run or a replay ends the same, as a deterministic
//! simulator's would; each run whose program cannot end on real threads (a deadlock, a trapped
//! call, a crash, an abort) is answered from a script of the end a conforming simulator reports.
//! Each case also refuses the ends it must refuse.
//!
//! Doors: the seam (`Simulator::run`, `replay`, `longest_input`), `threads.join_by`,
//! `threads.lock_by`, `threads.park_by`, `net.udp_bind`, `fs.metadata`.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use worldports::{
    Signal,
    conformance::{self, Breach, Program, RunEnd, Schedule, Simulator, StoppedThread},
};
use worldports_host::Parts;

use crate::simulator::{Ends, Unscheduled, seed_of};

/// The ends a script gives, by input; `None` runs the program.
pub(crate) type Script = fn(&str) -> Option<Scripted>;

/// A scripted end: a run's threads, or how it panicked or crashed.
pub(crate) enum Scripted {
    Stopped(&'static [(&'static str, &'static str)]),
    Panicked(&'static str),
    Crashed(Signal, &'static [(&'static str, &'static str)]),
}

/// A simulator that answers a conforming simulator's ends: scripted, or run once on
/// `Unscheduled` and kept.
pub(crate) struct Conforming {
    script: Script,
    kept: Mutex<HashMap<(u64, String), RunEnd>>,
    /// Whether a replay answers a run of another seed: a simulator that departs from its schedule.
    departs: bool,
}

impl Conforming {
    pub(crate) fn new(script: Script) -> Self {
        Self {
            script,
            kept: Mutex::new(HashMap::new()),
            departs: false,
        }
    }

    fn end(&self, seed: u64, program: Program<Parts>, input: &str) -> RunEnd {
        let schedule = Schedule::new(seed.to_be_bytes().to_vec());
        let threads = |all: &[(&str, &str)]| all.iter().map(|&(name, call)| StoppedThread::new(name, call)).collect();
        match (self.script)(input) {
            Some(Scripted::Stopped(all)) => RunEnd::Stopped {
                seed,
                schedule,
                threads: threads(all),
                unreplayable: false,
            },
            Some(Scripted::Panicked(payload)) => RunEnd::Panicked {
                seed,
                schedule,
                payload: payload.into(),
            },
            Some(Scripted::Crashed(signal, all)) => RunEnd::Crashed {
                seed,
                schedule,
                signal,
                threads: threads(all),
            },
            None => self
                .kept
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry((seed, input.to_owned()))
                .or_insert_with(|| Unscheduled.run(seed, program, input))
                .clone(),
        }
    }
}

impl Simulator for Conforming {
    type World = Parts;

    fn run(&self, seed: u64, program: Program<Parts>, input: &str) -> RunEnd {
        self.end(seed, program, input)
    }

    fn replay(&self, schedule: &Schedule, program: Program<Parts>, input: &str) -> RunEnd {
        let seed = seed_of(schedule);
        if self.departs {
            let RunEnd::Stopped { seed, schedule, threads, .. } = self.end(seed, program, input) else {
                return RunEnd::Finished {
                    seed,
                    schedule: Schedule::new(vec![0xff]),
                    output: "departed".into(),
                };
            };
            return RunEnd::Stopped {
                seed,
                schedule,
                threads,
                unreplayable: true,
            };
        }
        self.end(seed, program, input)
    }

    fn report_within(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn simulated_time_within(&self) -> Duration {
        Duration::from_secs(3600)
    }
}

/// Asserts `answer` is a breach of `call` whose text contains `said`.
#[track_caller]
pub(crate) fn refused(answer: &Result<(), Breach>, call: &str, said: &str) {
    assert!(matches!(answer, Err(Breach::Answer { call: c, what, .. }) if *c == call && what.contains(said)), "{answer:?}");
}

/// An end of `seed` 0 with an empty schedule.
pub(crate) fn finished(output: &str) -> RunEnd {
    RunEnd::Finished {
        seed: 0,
        schedule: Schedule::new(0_u64.to_be_bytes().to_vec()),
        output: output.into(),
    }
}

fn deadlock_script(input: &str) -> Option<Scripted> {
    (input.is_empty()).then_some(Scripted::Stopped(&[("main", "threads.park_by"), ("a", "threads.join_by"), ("b", "threads.join_by")]))
}

/// Doors: `threads.join_by`. The timed half runs for real.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn threads_sim_deadlock_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::threads_sim_deadlock(&Conforming::new(deadlock_script));
    assert!(answer.is_ok(), "{answer:?}");
    let wrong_order: Script = |input| {
        input
            .is_empty()
            .then_some(Scripted::Stopped(&[("main", "threads.park_by"), ("b", "threads.join_by"), ("a", "threads.join_by")]))
    };
    refused(&conformance::threads_sim_deadlock(&Conforming::new(wrong_order)), "Simulator::run", "not Stopped with threads");
    let departs = Conforming {
        departs: true,
        ..Conforming::new(deadlock_script)
    };
    refused(&conformance::threads_sim_deadlock(&departs), "Simulator::replay", "not as the run did");
    refused(&conformance::threads_sim_deadlock(&Ends(finished("joined"))), "Simulator::run", "not Stopped");
}

fn replay_script(input: &str) -> Option<Scripted> {
    (input == "stop").then_some(Scripted::Stopped(&[("main", "threads.join_by"), ("parked", "threads.park_by")]))
}

/// Doors: `threads.lock_by`, `threads.join_by`. The finishing program runs for real.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn sim_replay_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::sim_replay(&Conforming::new(replay_script));
    assert!(answer.is_ok(), "{answer:?}");
    let departs = Conforming {
        departs: true,
        ..Conforming::new(replay_script)
    };
    refused(&conformance::sim_replay(&departs), "Simulator::replay", "not as the run did");
    refused(&conformance::sim_replay(&Ends(finished("LRLRLX"))), "Simulator::run", "three of each letter");
}

fn bounded_script(input: &str) -> Option<Scripted> {
    match input {
        "poll" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("poll-a", "outside"), ("poll-b", "atomic.fetch_add")])),
        _ => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("holder", "outside"), ("display", "threads.lock_by")])),
    }
}

/// Doors: none of a part's: the run's report. Both programs are scripted.
#[test]
fn sim_bounded_report_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::sim_bounded_report(&Conforming::new(bounded_script));
    assert!(answer.is_ok(), "{answer:?}");
    let in_a_call: Script = |input| match input {
        "poll" => bounded_script(input),
        _ => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("holder", "io.write"), ("display", "threads.lock_by")])),
    };
    refused(&conformance::sim_bounded_report(&Conforming::new(in_a_call)), "Simulator::run", "naming the program's threads");
    let departs = Conforming {
        departs: true,
        ..Conforming::new(bounded_script)
    };
    refused(&conformance::sim_bounded_report(&departs), "Simulator::replay", "not as the run did");
}

fn answers_script(input: &str) -> Option<Scripted> {
    (input == "abort").then_some(Scripted::Panicked("SPX book crossed"))
}

/// Doors: `threads.join_by`. The assertion, the worker and the backtrace run for real.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn sim_trap_answers_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::sim_trap_answers(&Conforming::new(answers_script));
    assert!(answer.is_ok(), "{answer:?}");
    let second: Script = |input| (input == "abort").then_some(Scripted::Panicked("SPX book dropped mid-unwind"));
    refused(&conformance::sim_trap_answers(&Conforming::new(second)), "Simulator::run", "the first panic's payload");
    refused(&conformance::sim_trap_answers(&Ends(finished("SPX"))), "Simulator::run", "Panicked with the assertion's text");
}

fn trap_script(input: &str) -> Option<Scripted> {
    match input {
        "spawn" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("bypass", "trap.clone3")])),
        "instant" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("bypass", "trap.vdso")])),
        "stdin" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("bypass", "trap.read")])),
        _ => None,
    }
}

/// Doors: `threads.spawn`, `threads.join_by`. The named and unnamed spawns run for real.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn sim_trap_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::sim_trap(&Conforming::new(trap_script));
    assert!(answer.is_ok(), "{answer:?}");
    let not_a_clone: Script = |input| match input {
        "spawn" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("bypass", "trap.futex")])),
        _ => trap_script(input),
    };
    refused(&conformance::sim_trap(&Conforming::new(not_a_clone)), "Simulator::run", "`trap.clone` call");
    let main_named: Script = |input| match input {
        "instant" => Some(Scripted::Stopped(&[("main", "trap.vdso")])),
        _ => trap_script(input),
    };
    refused(&conformance::sim_trap(&Conforming::new(main_named)), "Simulator::run", "`bypass` in a `trap.` call");
    refused(&conformance::sim_trap(&Unscheduled), "Simulator::run", "Stopped with `bypass`");
}

/// Doors: `net.udp_bind`, `fs.write`, `fs.metadata`. The program runs for real, once per seed.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn sim_inputs_replay_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::sim_inputs_replay(&Conforming::new(|_| None));
    assert!(answer.is_ok(), "{answer:?}");
    refused(&conformance::sim_inputs_replay(&Unscheduled), "Simulator::run", "a second run with the same input");
    refused(&conformance::sim_inputs_replay(&Ends(finished("0000000000000000 0x1 1 1"))), "Simulator::run", "the input's digest");

    /// A simulator that carries less than the floor.
    struct Short;
    impl Simulator for Short {
        type World = Parts;
        fn run(&self, seed: u64, program: Program<Parts>, input: &str) -> RunEnd {
            Unscheduled.run(seed, program, input)
        }
        fn replay(&self, schedule: &Schedule, program: Program<Parts>, input: &str) -> RunEnd {
            Unscheduled.replay(schedule, program, input)
        }
        fn report_within(&self) -> Duration {
            Duration::from_secs(5)
        }
        fn simulated_time_within(&self) -> Duration {
            Duration::from_secs(3600)
        }
        fn longest_input(&self) -> usize {
            4096
        }
    }
    refused(&conformance::sim_inputs_replay(&Short), "Simulator::longest_input", "below the floor");
}

fn fault_script(_input: &str) -> Option<Scripted> {
    Some(Scripted::Crashed(Signal::SEGV, &[("main", "threads.join_by"), ("faulting", "outside")]))
}

/// Doors: `signals.pthread_sigmask`. Both programs are scripted.
#[test]
fn sim_trap_fault_passes_a_conforming_simulator_and_refuses_the_rest() {
    let answer = conformance::sim_trap_fault(&Conforming::new(fault_script));
    assert!(answer.is_ok(), "{answer:?}");
    let stopped: Script = |input| match input {
        "blocked" => Some(Scripted::Stopped(&[("main", "threads.join_by"), ("faulting", "trap.rt_sigprocmask")])),
        _ => fault_script(input),
    };
    refused(&conformance::sim_trap_fault(&Conforming::new(stopped)), "Simulator::run", "Crashed by `SIGSEGV`");
    let aborted: Script = |_| Some(Scripted::Crashed(Signal::ABRT, &[("main", "threads.join_by"), ("faulting", "outside")]));
    refused(&conformance::sim_trap_fault(&Conforming::new(aborted)), "Simulator::run", "Crashed by `SIGSEGV`");
    let elsewhere: Script = |_| Some(Scripted::Crashed(Signal::SEGV, &[("main", "outside")]));
    refused(&conformance::sim_trap_fault(&Conforming::new(elsewhere)), "Simulator::run", "naming `faulting`");
    let panicked: Script = |_| Some(Scripted::Panicked("segmentation fault"));
    refused(&conformance::sim_trap_fault(&Conforming::new(panicked)), "Simulator::run", "Crashed by `SIGSEGV`");
}
