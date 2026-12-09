//! The world tier's one test binary: every conformance case on `Host`, on `parts! {}` and on a
//! world implemented outside the crate, plus composition, the kernel floor and the clocks.

mod clock;
mod compile;
mod env;
mod fs;
mod host;
mod parts;
mod timestamp;

use std::{
    fs::remove_dir_all,
    ops::Deref,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
};

use outside::Bench;
use worldports::{Env, Host, World};

/// A directory no other case uses, under the world's temporary directory.
fn scratch<W: World>(w: &W, case: &str) -> Scratch {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    Scratch(w.env().temp_dir().join(format!("worldports-{}-{case}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed))))
}

/// A case's directory, removed from the real files when the case ends. A world whose files are
/// in memory never created it there, so there is nothing to remove.
struct Scratch(PathBuf);

impl Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A case that failed before creating its directory leaves nothing to remove.
        let _ = remove_dir_all(&self.0);
    }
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
