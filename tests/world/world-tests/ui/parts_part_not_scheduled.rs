use std::ffi::OsString;

use worldports::{Env, NoThreads, Scheduled, World};
use worldports_host::{LibcThreads, parts};

/// An environment scheduled only by real threads.
#[derive(Clone)]
struct RealOnly;

impl Env for RealOnly {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, _key: &str) -> Option<OsString> {
        None
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        Vec::new()
    }
}

impl Scheduled<LibcThreads> for RealOnly {}

/// A program's root, which takes any world.
fn in_world<W: World>(_w: W) {}

fn main() {
    in_world(parts! { env: RealOnly, threads: NoThreads });
}
