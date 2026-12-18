//! Fixture: a whole world, every part of one, implemented outside worldports through the
//! contract's public items alone, as a simulator is. It names no implementation of the
//! contract, so it proves the traits are open, and that a world needs nothing but the contract.

mod clock;
mod descriptor;
mod env;
mod fs;
mod loader;
mod net;
mod os;
mod random;
mod ring;
mod shm;

use std::{
    any::Any,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
};

pub use self::{
    clock::BenchClock,
    descriptor::Token,
    env::MapEnv,
    fs::{MemDir, MemFile, MemFs},
    loader::MemLoader,
    net::Offline,
    os::{HeapMapping, MemFd, MemOs, NeverForked},
    random::SeededRandom,
    ring::{MemCompletion, MemRing},
    shm::{HeapRegion, MemShm},
};
use worldports::{CallEnd, Cells, KernelTooOld, KernelVersion, NoNet, NoProcesses, NoSignals, NoThreads, Port, Scheduled, Table, Threads, Timestamp, TypedCall, Verdict, World, WorldCell};

/// A whole world of its own, built from the contract alone.
///
/// A hand-moved clock, in-memory files, a filled environment, system calls and shared memory on
/// the heap, a linker holding the main program, seeded randomness, no network, a kernel release it declares, and a
/// journal of the labelled calls the program makes.
#[derive(Clone, Debug)]
pub struct Bench {
    /// The clock.
    pub clock: BenchClock,
    /// The files.
    pub fs: MemFs,
    /// The environment.
    pub env: MapEnv,
    /// The system calls.
    pub os: MemOs,
    /// The shared memory.
    pub shm: MemShm,
    /// The dynamic linker.
    pub loader: MemLoader,
    /// The randomness, from a fixed seed.
    pub random: SeededRandom,
    /// The kernel release the bench declares: what its kernel check reads.
    pub release: &'static str,
    /// The bench's own cells: a simulated machine never shares the process's values.
    pub cells: Cells,
    /// Each labelled call and point the program reached, in order: `enter quotes.save fs.write`,
    /// `leave`, `reach quotes.published`.
    pub journal: Arc<Mutex<Vec<String>>>,
}

impl Bench {
    /// Returns the journal's lines so far.
    #[must_use]
    pub fn journal(&self) -> Vec<String> {
        self.journal.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn note(&self, line: String) {
        self.journal.lock().unwrap_or_else(PoisonError::into_inner).push(line);
    }
}

impl Bench {
    /// Returns a bench at its clock's anchor (its calendar reads `2026-12-09T14:30:00Z`), with no files, no variables, no regions and
    /// kernel `7.0.0`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            clock: BenchClock::starting(Timestamp::ZERO),
            fs: MemFs::default(),
            env: MapEnv::default(),
            os: MemOs,
            shm: MemShm::default(),
            loader: MemLoader,
            random: SeededRandom::new([0x5e; 32]),
            release: "7.0.0",
            cells: Cells::new(),
            journal: Arc::default(),
        }
    }
}

impl Default for Bench {
    fn default() -> Self {
        Self::new()
    }
}

/// The bench's parts never block a thread the world would need to schedule: each is scheduled
/// by every `Threads`.
macro_rules! scheduled_by_any {
    ($($part:ty),*) => {$(
        impl<T: Threads> Scheduled<T> for $part {}
    )*};
}

scheduled_by_any!(BenchClock, MemFs, MapEnv, MemOs, MemShm, MemLoader, SeededRandom);

impl World for Bench {
    type Clock = BenchClock;
    type Fs = MemFs;
    type Env = MapEnv;
    type Os = MemOs;
    type Net = NoNet;
    type Processes = NoProcesses;
    type Signals = NoSignals;
    type Shm = MemShm;
    type Loader = MemLoader;
    type Random = SeededRandom;
    type Threads = NoThreads;
    type Endpoint<P: Port> = Offline<P>;
    type Store<T: Table> = Offline<T>;

    fn enter_call(&self, _: &TypedCall<'_>) -> Verdict {
        Verdict::Run
    }
    fn leave_call(&self, _: &TypedCall<'_>, _: CallEnd<'_>) {}

    fn clock(&self) -> BenchClock {
        self.clock.clone()
    }

    fn fs(&self) -> &MemFs {
        &self.fs
    }

    fn env(&self) -> &MapEnv {
        &self.env
    }

    fn os(&self) -> &MemOs {
        &self.os
    }

    fn net(&self) -> &NoNet {
        &NoNet
    }

    fn processes(&self) -> &NoProcesses {
        &NoProcesses
    }

    fn signals(&self) -> &NoSignals {
        &NoSignals
    }

    fn shm(&self) -> &MemShm {
        &self.shm
    }

    fn loader(&self) -> &MemLoader {
        &self.loader
    }

    fn random(&self) -> &SeededRandom {
        &self.random
    }

    fn threads(&self) -> &NoThreads {
        &NoThreads
    }

    fn endpoint<P: Port>(&self, _port: P, _addr: SocketAddr) -> Offline<P> {
        Offline::new()
    }

    fn store<T: Table>(&self, _table: T, _url: &str) -> Offline<T> {
        Offline::new()
    }

    fn enter_site(&self, site: &'static str, call: &'static str) {
        self.note(format!("enter {site} {call}"));
    }

    fn leave_site(&self) {
        self.note("leave".to_owned());
    }

    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        self.note(format!("reach {point}{}", if payload.is_some() { " with a payload" } else { "" }));
    }

    fn cached<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T> {
        self.cells.cached(self, cell, init)
    }

    fn cached_by<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T> {
        self.cells.cached_by(self, cell, deadline, init)
    }

    fn install<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, value: T) -> &'static T {
        self.cells.install(self, cell, value)
    }

    /// A simulated kernel is the one the bench declares.
    fn check_kernel(&self) -> Result<(), KernelTooOld> {
        KernelVersion::check_release(self.release).map(drop)
    }
}
