//! The world tier's one test binary: every conformance case on `Host`, on `parts! {}` and on a
//! world implemented outside the crate, plus composition, the kernel floor and the clocks.

mod clock;
mod env;
mod fs;
mod host;
mod parts;
mod timestamp;

use std::{
    path::PathBuf,
    process,
    sync::atomic::{AtomicU32, Ordering},
};

use outside::Bench;
use worldports::{Env, Host, World};

/// A directory no other case uses, under the world's temporary directory.
fn scratch<W: World>(w: &W, case: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    w.env().temp_dir().join(format!("worldports-{}-{case}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// Runs `case` on each world a conformance case must hold for, naming the world on failure.
macro_rules! on_every_world {
    ($case:path) => {{
        $case(&$crate::Host, "Host");
        $case(&::worldports::parts! {}, "parts! {}");
        $case(&$crate::Bench::new(), "outside Bench");
    }};
}
pub(crate) use on_every_world;
