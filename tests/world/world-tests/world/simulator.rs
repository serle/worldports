//! The conformance seam: the simulator-only cases run through a simulator with no scheduler, and
//! a case refuses a run that did not finish.
//!
//! Doors: `World::cached_by`, `World::cached`, `threads.spawn`, `threads.join_by`,
//! `threads.park_by`, `threads.unpark`, `clock.now`, `clock.sleep_by`.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    thread,
    time::Duration,
};

use world_tests::SimThreads;
use worldports::{
    NoEnv, NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, World, WorldCell,
    conformance::{self, Breach, Program, RunEnd, Schedule, Simulator, StoppedThread, panic_text},
};
use worldports_host::{ManualClock, Parts, parts};

/// A simulator with no scheduler: each run's program runs on a thread of its own in a fresh
/// `parts! {}` world, every thread real. It offers the seam without meeting the obligations: a
/// run ends `Finished`, `Failed` or `Panicked`, and its schedule is the seed's bytes.
pub(crate) struct Unscheduled;

impl Simulator for Unscheduled {
    type World = Parts;

    fn run(&self, seed: u64, program: Program<Parts>, input: &str) -> RunEnd {
        let schedule = Schedule::new(seed.to_be_bytes().to_vec());
        let input = input.to_owned();
        let ran = thread::spawn(move || catch_unwind(AssertUnwindSafe(|| program.call(parts! {}, &input))))
            .join()
            .expect("the run's thread catches its panic");
        match ran {
            Ok(Ok(output)) => RunEnd::Finished { seed, schedule, output },
            Ok(Err(breach)) => RunEnd::Failed {
                seed,
                schedule,
                message: breach.to_string(),
            },
            Err(payload) => RunEnd::Panicked {
                seed,
                schedule,
                payload: panic_text(&*payload),
            },
        }
    }

    fn replay(&self, schedule: &Schedule, program: Program<Parts>, input: &str) -> RunEnd {
        self.run(seed_of(schedule), program, input)
    }

    fn report_within(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn simulated_time_within(&self) -> Duration {
        Duration::from_secs(3600)
    }
}

/// Returns the seed a schedule of the seed's bytes holds.
pub(crate) fn seed_of(schedule: &Schedule) -> u64 {
    schedule.as_bytes().try_into().map_or(0, u64::from_be_bytes)
}

/// A simulator that runs nothing and answers the end it was given.
pub(crate) struct Ends(pub(crate) RunEnd);

impl Simulator for Ends {
    type World = Parts;

    fn run(&self, _seed: u64, _program: Program<Parts>, _input: &str) -> RunEnd {
        self.0.clone()
    }

    fn replay(&self, _schedule: &Schedule, _program: Program<Parts>, _input: &str) -> RunEnd {
        self.0.clone()
    }

    fn report_within(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn simulated_time_within(&self) -> Duration {
        Duration::from_secs(3600)
    }
}

/// Doors: `World::cached_by`, `World::cached`.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn threads_sim_cached_wait() {
    if let Err(breach) = conformance::threads_sim_cached_wait(&Unscheduled) {
        panic!("a simulator with no scheduler: {breach}");
    }
}

/// A run that failed, panicked, stopped or finished with another output is a breach of the run,
/// naming the end.
#[test]
fn a_sim_case_fails_when_its_run_does_not_finish() {
    let schedule = Schedule::new(0_u64.to_be_bytes().to_vec());
    let stopped = RunEnd::Stopped {
        seed: 0,
        schedule: schedule.clone(),
        threads: vec![StoppedThread::new("case-in-init", "threads.park_by")],
        unreplayable: false,
    };
    let panicked = RunEnd::Panicked {
        seed: 0,
        schedule: schedule.clone(),
        payload: "no SPX quote".into(),
    };
    let failed = RunEnd::Failed {
        seed: 0,
        schedule: schedule.clone(),
        message: "threads_sim_cached_wait: `World::cached_by` answered None".into(),
    };
    let other = RunEnd::Finished {
        seed: 0,
        schedule,
        output: "something else".into(),
    };
    for (end, said) in [(stopped, "case-in-init"), (panicked, "no SPX quote"), (failed, "answered None"), (other, "something else")] {
        let answer = conformance::threads_sim_cached_wait(&Ends(end));
        assert!(matches!(&answer, Err(Breach::Answer { call: "Simulator::run", what, .. }) if what.contains(said)), "{answer:?}");
    }
}

/// An end that carries another seed than the run's is a breach of the run.
#[test]
fn a_sim_case_refuses_an_end_with_another_seed() {
    let end = RunEnd::Finished {
        seed: 99,
        schedule: Schedule::new(vec![]),
        output: "cached_wait ran".into(),
    };
    let answer = conformance::threads_sim_cached_wait(&Ends(end));
    assert!(
        matches!(&answer, Err(Breach::Answer { call: "Simulator::run", what, .. }) if what.contains("carries seed 99")),
        "{answer:?}"
    );
}

/// A simulator whose runs take `run_for` of real time, and whose stated bounds are `report` and
/// `simulated`.
struct Slow {
    run_for: Duration,
    report: Duration,
    simulated: Duration,
}

impl Simulator for Slow {
    type World = Parts;

    fn run(&self, seed: u64, _program: Program<Parts>, _input: &str) -> RunEnd {
        thread::sleep(self.run_for);
        RunEnd::Finished {
            seed,
            schedule: Schedule::new(vec![]),
            output: "cached_wait ran".into(),
        }
    }

    fn replay(&self, _schedule: &Schedule, program: Program<Parts>, input: &str) -> RunEnd {
        self.run(0, program, input)
    }

    fn report_within(&self) -> Duration {
        self.report
    }

    fn simulated_time_within(&self) -> Duration {
        self.simulated
    }
}

/// A simulator whose simulated-time bound is no longer than the case's own waits is a breach of
/// that bound, before any run.
#[test]
fn a_sim_case_refuses_a_simulated_time_bound_below_its_waits() {
    let short = Slow {
        run_for: Duration::ZERO,
        report: Duration::from_secs(5),
        simulated: Duration::from_secs(1),
    };
    let answer = conformance::threads_sim_cached_wait(&short);
    assert!(
        matches!(
            &answer,
            Err(Breach::Answer {
                call: "Simulator::simulated_time_within",
                ..
            })
        ),
        "{answer:?}"
    );
}

/// A run still going well past the simulator's stated report bound aborts the process with a
/// report, rather than hanging the suite: run in a forked child, which must end by `SIGABRT`.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_sim_run_past_its_report_bound_aborts_rather_than_hangs() {
    let hangs = Slow {
        run_for: Duration::from_secs(60),
        report: Duration::ZERO,
        simulated: Duration::from_secs(3600),
    };
    // SAFETY: the child runs the case and leaves by `_exit` or the abort, running none of the
    // parent's destructors; glibc's `malloc` has its own fork handlers.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork");
    if pid == 0 {
        let _ = conformance::threads_sim_cached_wait(&hangs);
        // SAFETY: ends the child at once; reaching here means the run was not cut short.
        unsafe { libc::_exit(1) };
    }
    let mut status = 0;
    // SAFETY: `status` is a writable `int`; `pid` is this process's child.
    assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid, "waitpid");
    assert!(libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGABRT, "the child ended {status:#x}, not by `SIGABRT`");
}

/// A program that panics: what `Unscheduled` answers for it, and a replay of its printed schedule.
fn crosses(_w: Parts, _input: &str) -> Result<String, Breach> {
    panic!("SPX book crossed")
}

/// The seam's values: a replay of a run's schedule ends as the run did, and a printed schedule
/// reads back equal.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn a_replay_of_a_printed_schedule_ends_as_the_run_did() {
    let program = Program::new(crosses);
    let end = Unscheduled.run(42, program, "");
    let RunEnd::Panicked { seed: 42, schedule, payload } = &end else {
        panic!("{end:?}");
    };
    assert_eq!(payload, "SPX book crossed");
    let read: Schedule = schedule.to_string().parse().expect("a printed schedule reads back");
    assert_eq!(Unscheduled.replay(&read, program, ""), end);
}

/// A program's input reaches it unchanged, its output is the end's, and its breach is the end's
/// message; a closure that captures nothing is a program.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn a_run_hands_the_input_over_and_answers_the_programs_output_or_breach() {
    let echo = Program::new(|_: Parts, input: &str| Ok(input.to_owned()));
    let long = "SPX".repeat(20_000);
    assert!(matches!(Unscheduled.run(1, echo, &long), RunEnd::Finished { seed: 1, output, .. } if output == long));
    let refuses = Program::new(|_: Parts, input: &str| {
        Err(Breach::Answer {
            case: "echo",
            call: "clock.now",
            what: input.to_owned(),
        })
    });
    let end = Unscheduled.run(2, refuses, "went backwards");
    assert!(matches!(&end, RunEnd::Failed { seed: 2, message, .. } if message == "echo: `clock.now` went backwards"), "{end:?}");
    assert_eq!(Simulator::longest_input(&Unscheduled), 64 * 1024, "the provided bound is the floor");
}

/// Every part of a world under the simulated threads is scheduled by them, the cells too: with its
/// own cells it compiles, where the process's cells do not (`ui/parts_simulated_threads_with_process_cells.rs`).
#[test]
fn a_world_of_simulated_threads_composes_with_its_own_cells() {
    fn in_world<W: World>(w: W) -> W {
        w
    }
    let w = in_world(parts! {
        clock: ManualClock::at("2026-12-11T14:30:00Z"),
        fs: NoFs,
        env: NoEnv,
        os: NoOs,
        net: NoNet,
        processes: NoProcesses,
        signals: NoSignals,
        shm: NoShm,
        loader: NoLoader,
        random: NoRandom,
        threads: SimThreads,
    });
    static CELL: WorldCell<u32> = WorldCell::new();
    assert_eq!(w.cached(&CELL, || 6050), Some(&6050));
}
