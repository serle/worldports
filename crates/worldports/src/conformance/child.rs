//! `Forker`: how the cases that fork run their check in a forked copy of the process.

use super::Breach;

/// Runs a check in a forked copy of this process, for the cases that fork.
///
/// Forking is the caller's: a real world forks the process, and a simulated world without a
/// scheduler forks its simulated one. A world whose `Threads` is a simulator's scheduler refuses
/// fork and runs none of these cases.
///
/// ```
/// use worldports::conformance::{Breach, ChildEnd, Forker};
///
/// /// A forker for a world with no fork: every check "ends" without running.
/// struct NoFork;
///
/// impl Forker for NoFork {
///     fn run_in_child(&self, _check: &mut dyn FnMut() -> Result<(), Breach>) -> ChildEnd {
///         ChildEnd::Other
///     }
/// }
/// ```
pub trait Forker {
    /// Runs `check` in a child forked from this process, ends the child without running the
    /// parent's destructors, and answers how it ended.
    ///
    /// A breach the check answers is the forker's to report from the child (on its standard
    /// error, say), since the child's memory is not the parent's.
    fn run_in_child(&self, check: &mut dyn FnMut() -> Result<(), Breach>) -> ChildEnd;
}

/// How a forked child's check ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChildEnd {
    /// The check answered `Ok(())`, and the child exited.
    Passed,
    /// The check answered a breach.
    Breached,
    /// The check panicked.
    Panicked,
    /// The child ended any other way: killed by a signal, or an exit the forker did not make.
    Other,
}

/// Runs `check` in a child through `forker`, answering a breach of `case` unless it passed.
pub(super) fn in_child(case: &'static str, forker: &impl Forker, mut check: impl FnMut() -> Result<(), Breach>) -> Result<(), Breach> {
    match forker.run_in_child(&mut check) {
        ChildEnd::Passed => Ok(()),
        end => Err(Breach::Child { case, end }),
    }
}
