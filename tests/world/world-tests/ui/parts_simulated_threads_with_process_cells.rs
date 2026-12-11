use world_tests::SimThreads;
use worldports::{Cells, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, World};
use worldports_host::{ManualClock, parts};

/// A program's root, which takes any world.
fn in_world<W: World>(_w: W) {}

fn main() {
    // Every part is scheduled by the simulated threads; the process's cells are not.
    in_world(parts! {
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
        cells: Cells::PROCESS,
    });
}
