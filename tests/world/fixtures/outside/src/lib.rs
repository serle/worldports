//! Fixture: a world, and every part of one, implemented outside worldports through its public API
//! only. Only a crate boundary hides `pub(crate)`, so this proves the trait is open where a module
//! of the test package could not.

mod fs;

use std::{
    collections::BTreeMap,
    ffi::OsString,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

pub use fs::MemFs;
use worldports::{Clock, ClockJoin, ClockSpawn, Env, KernelTooOld, KernelVersion, ManualClock, ProcessClock, SystemClock, Timestamp, World};

/// An environment a test fills, shared by every clone.
#[derive(Clone, Debug, Default)]
pub struct MapEnv(Arc<Mutex<BTreeMap<String, String>>>);

impl MapEnv {
    /// Sets `key` to `value`.
    pub fn set(&self, key: &str, value: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(key.into(), value.into());
    }
}

impl Env for MapEnv {
    fn var(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned()
    }

    fn var_os(&self, key: &str) -> Option<OsString> {
        self.var(key).map(OsString::from)
    }

    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(k, v)| (k.into(), v.into())).collect()
    }
}

/// A process clock defined outside the crate: the system clock, under its own name, so
/// `Host<WallClock>` is a production world on it.
#[derive(Clone, Copy, Debug, Default)]
pub struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Timestamp {
        SystemClock.now()
    }

    fn sleep_until(&self, t: Timestamp) -> impl Future<Output = ()> + Send + use<> {
        SystemClock.sleep_until(t)
    }

    fn block_until(&self, t: Timestamp) {
        SystemClock.block_until(t);
    }
}

impl ClockSpawn for WallClock {
    fn spawn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> ClockJoin<T> {
        ClockJoin::new(thread::spawn(f))
    }
}

impl ProcessClock for WallClock {
    fn process() -> &'static Self {
        &WallClock
    }
}

/// A whole world of its own: a hand-moved clock, in-memory files, a filled environment, and a
/// kernel release it declares.
#[derive(Clone, Debug)]
pub struct Bench {
    /// The clock.
    pub clock: ManualClock,
    /// The files.
    pub fs: MemFs,
    /// The environment.
    pub env: MapEnv,
    /// The kernel release the bench declares, checked as well as the running one.
    pub release: &'static str,
}

impl Bench {
    /// Returns a bench at `2026-12-09T14:30:00Z`, with no files, no variables and kernel `7.0.0`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            clock: ManualClock::at("2026-12-09T14:30:00Z"),
            fs: MemFs::default(),
            env: MapEnv::default(),
            release: "7.0.0",
        }
    }
}

impl Default for Bench {
    fn default() -> Self {
        Self::new()
    }
}

impl World for Bench {
    type Clock = ManualClock;
    type Fs = MemFs;
    type Env = MapEnv;

    fn clock(&self) -> ManualClock {
        self.clock.clone()
    }

    fn fs(&self) -> &MemFs {
        &self.fs
    }

    fn env(&self) -> &MapEnv {
        &self.env
    }

    fn check_kernel(&self) -> Result<(), KernelTooOld> {
        KernelVersion::running()?;
        KernelVersion::check_release(self.release).map(drop)
    }
}
