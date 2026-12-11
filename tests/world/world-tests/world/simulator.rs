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
    conformance::{self, Breach, RunEnd, Schedule, Simulator, StoppedThread},
};
use worldports_host::{ManualClock, Parts, parts};

/// A simulator with no scheduler: each run's program runs on a thread of its own in a fresh
/// `parts! {}` world, every thread real. It offers the seam without meeting the obligations: a
/// run ends `Finished` or `Panicked`, and its schedule is the seed's bytes.
struct Unscheduled;

impl Simulator for Unscheduled {
    type World = Parts;

    fn run(&self, seed: u64, program: impl FnOnce(Parts) + Send + 'static) -> RunEnd {
        let ran = thread::spawn(move || catch_unwind(AssertUnwindSafe(|| program(parts! {}))))
            .join()
            .expect("the run's thread catches its panic");
        match ran {
            Ok(()) => RunEnd::Finished,
            Err(payload) => RunEnd::Panicked {
                seed,
                schedule: Schedule::new(seed.to_be_bytes().to_vec()),
                payload: payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_default(),
            },
        }
    }

    fn replay(&self, schedule: &Schedule, program: impl FnOnce(Parts) + Send + 'static) -> RunEnd {
        let seed = schedule.as_bytes().try_into().map_or(0, u64::from_be_bytes);
        self.run(seed, program)
    }

    fn report_within(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn simulated_time_within(&self) -> Duration {
        Duration::from_secs(3600)
    }
}

/// A simulator that runs nothing and answers the end it was given.
struct Ends(RunEnd);

impl Simulator for Ends {
    type World = Parts;

    fn run(&self, _seed: u64, _program: impl FnOnce(Parts) + Send + 'static) -> RunEnd {
        self.0.clone()
    }

    fn replay(&self, _schedule: &Schedule, _program: impl FnOnce(Parts) + Send + 'static) -> RunEnd {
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

/// A run that panicked, stopped or never ran the program is a breach of the run, naming the end.
#[test]
fn a_sim_case_fails_when_its_run_does_not_finish() {
    let schedule = Schedule::new(vec![0x5f]);
    let stopped = RunEnd::Stopped {
        seed: 0,
        schedule: schedule.clone(),
        threads: vec![StoppedThread {
            name: "case-in-init".into(),
            call: "threads.park_by",
        }],
        unreplayable: false,
    };
    let panicked = RunEnd::Panicked {
        seed: 0,
        schedule,
        payload: "no SPX quote".into(),
    };
    for (end, said) in [(stopped, "case-in-init"), (panicked, "no SPX quote"), (RunEnd::Finished, "without running the program")] {
        let answer = conformance::threads_sim_cached_wait(&Ends(end));
        assert!(matches!(&answer, Err(Breach::Answer { call: "Simulator::run", what, .. }) if what.contains(said)), "{answer:?}");
    }
}

/// The seam's values: a replay of a run's schedule ends as the run did, and a printed schedule
/// reads back equal.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn a_replay_of_a_printed_schedule_ends_as_the_run_did() {
    let program = |_: Parts| panic!("SPX book crossed");
    let end = Unscheduled.run(42, program);
    let RunEnd::Panicked { seed: 42, schedule, payload } = &end else {
        panic!("{end:?}");
    };
    assert_eq!(payload, "SPX book crossed");
    let read: Schedule = schedule.to_string().parse().expect("a printed schedule reads back");
    assert_eq!(Unscheduled.replay(&read, program), end);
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
