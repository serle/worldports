//! `Served`: what a world declares it serves, and the whole list of cases run against that.

use core::fmt;
use std::{string::String, vec::Vec};

use super::{Breach, Forker, ListedCase, LoaderProbe, LoaderSet, XdpLink};
use crate::{Part, World};

/// What a world serves, as its author declares it, and what the caller can give the cases: the
/// whole list is run against it, with no case named by hand.
///
/// A case the declaration says is served must pass. A case it says is not served must answer
/// the unserved breach ([`Breach::is_unserved`]): it is run all the same, so that a declaration
/// left behind by the world is found. A case added in a later release is run, or reported as
/// unserved, with no change here.
///
/// ```no_run
/// use worldports::{Part, World, conformance::Served};
///
/// /// Checks a world that serves files, a clock, randomness and threads, and of the files
/// /// part everything but `rename_at`. Its clock moves only when the test moves it.
/// fn check<W: World>(w: &W) {
///     let mut served = Served::parts(&[Part::CLOCK, Part::FS, Part::RANDOM, Part::THREADS]);
///     served.except = &["fs.rename_at"];
///     served.clock_moves = false;
///     let report = served.check(w);
///     assert!(report.is_clean(), "{report}");
/// }
/// ```
#[derive(Clone, Copy)]
pub struct Served<'a> {
    /// The parts the world serves. A case that needs any other part is expected to be unserved.
    pub parts: &'a [Part],
    /// The calls of those parts that the world does not serve, by entry name (`fs.rename_at`):
    /// a method it leaves to the default that refuses, or a provided one whose own calls it
    /// leaves out. A case that needs one is expected to be unserved.
    pub except: &'a [&'a str],
    /// Whether the world's clock moves while a case's thread waits. Where it does not (a clock
    /// only the caller moves), the cases that wait on it are not run: they would never return.
    pub clock_moves: bool,
    /// Whether the caller has the process to itself. Where it has not, the cases that raise
    /// signals in the process are not run.
    pub own_process: bool,
    /// The caller's way to fork, for the cases that fork; without one they are not run, and
    /// they are not run without [`own_process`](Self::own_process) either.
    pub forker: Option<&'a dyn Forker>,
    /// A library the world's loader holds and a symbol it defines, for
    /// [`loader_coherence`](super::loader_coherence); without one that case is not run.
    pub loader_probe: Option<LoaderProbe<'a>>,
    /// A set of libraries the world's loader opened, for
    /// [`loader_set_coherence`](super::loader_set_coherence); without one that case is not run.
    pub loader_set: Option<LoaderSet<'a>>,
    /// Two ends of a link and the caller's way to steer frames to a socket, for the `AF_XDP`
    /// cases that move frames; without one those cases are not run.
    pub xdp_link: Option<XdpLink<'a>>,
}

impl fmt::Debug for Served<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Served")
            .field("parts", &self.parts)
            .field("except", &self.except)
            .field("clock_moves", &self.clock_moves)
            .field("own_process", &self.own_process)
            .field("forker", &self.forker.is_some())
            .field("loader_probe", &self.loader_probe)
            .field("loader_set", &self.loader_set)
            .field("xdp_link", &self.xdp_link)
            .finish()
    }
}

impl<'a> Served<'a> {
    /// Returns the declaration of a world that serves `parts` whole, whose clock moves, in a
    /// process the caller shares, with no forker and no probe.
    #[must_use]
    pub const fn parts(parts: &'a [Part]) -> Self {
        Self {
            parts,
            except: &[],
            clock_moves: true,
            own_process: false,
            forker: None,
            loader_probe: None,
            loader_set: None,
            xdp_link: None,
        }
    }

    /// Returns the declaration of a world that serves every part.
    #[must_use]
    pub const fn everything() -> Self {
        Self::parts(&Part::ALL)
    }

    /// Returns whether the declaration says `case` is served: every part the case needs is
    /// served, and none of the calls it requires is excepted.
    #[must_use]
    pub fn serves<W>(&self, case: &ListedCase<W>) -> bool {
        case.needs().all(|part| self.parts.contains(&part)) && !case.requires().iter().any(|call| self.except.contains(call))
    }

    /// Returns why `case` cannot be run as the caller stands, or `None` if it can.
    #[must_use]
    pub fn not_run<W>(&self, case: &ListedCase<W>) -> Option<NotRun> {
        if case.waits() && !self.clock_moves {
            Some(NotRun::ClockDoesNotMove)
        } else if case.needs_own_process() && !self.own_process {
            Some(NotRun::SharedProcess)
        } else {
            case.lacks(self)
        }
    }

    /// Runs every listed case on `w`, one after another on this thread, and returns each
    /// case's outcome against the declaration.
    pub fn check<W: World>(&self, w: &W) -> Report {
        let outcomes = ListedCase::<W>::all().map(|case| (case.name(), self.outcome(w, &case))).collect();
        Report { outcomes }
    }

    /// Runs `case` on `w` unless the caller cannot, and returns its outcome against the
    /// declaration.
    pub fn outcome<W: World>(&self, w: &W, case: &ListedCase<W>) -> Outcome {
        if let Some(why) = self.not_run(case) {
            return Outcome::NotRun(why);
        }
        let answer = match case.run_given(w, self) {
            Ok(answer) => answer,
            Err(why) => return Outcome::NotRun(why),
        };
        match (self.serves(case), answer) {
            (true, Ok(())) => Outcome::Passed,
            (false, Err(breach)) if breach.is_unserved() => Outcome::Unserved(breach),
            (true, Err(breach)) if breach.is_unserved() => Outcome::LeftOut(breach),
            (false, Ok(())) => Outcome::ServedAfterAll,
            (_, Err(breach)) => Outcome::Breached(breach),
        }
    }
}

/// Why a case was not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NotRun {
    /// The case waits on the world's clock, which the declaration says does not move.
    ClockDoesNotMove,
    /// The case needs the process to itself, which the caller has not.
    SharedProcess,
    /// The case forks, and the caller gave no forker.
    NoForker,
    /// The case looks at a library the world's loader holds, and the caller gave no
    /// [`Served::loader_probe`].
    NoLoaderProbe,
    /// The case looks at a set of libraries the world's loader opened, and the caller gave no
    /// [`Served::loader_set`].
    NoLoaderSet,
    /// The case moves frames between two `AF_XDP` sockets, and the caller gave no
    /// [`Served::xdp_link`].
    NoXdpLink,
}

/// How one case ended, against what the world declares it serves.
#[derive(Debug)]
#[non_exhaustive]
pub enum Outcome {
    /// The world serves the case, and it passed.
    Passed,
    /// The world does not serve the case, and the case said so: the breach names the call.
    Unserved(Breach),
    /// The case was not run.
    NotRun(NotRun),
    /// The case saw a rule broken. A failure.
    Breached(Breach),
    /// The declaration says the case is served, and the world answered a call of it as
    /// unserved: the world forgot the call, or the declaration should except it. A failure.
    LeftOut(Breach),
    /// The declaration says the case is not served, and it passed: the declaration is behind
    /// the world. A failure.
    ServedAfterAll,
}

impl Outcome {
    /// Returns whether the outcome is one of the three failures.
    #[must_use]
    pub const fn is_failure(&self) -> bool {
        matches!(self, Self::Breached(_) | Self::LeftOut(_) | Self::ServedAfterAll)
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Passed => f.write_str("passed"),
            Self::Unserved(breach) => write!(f, "unserved, as declared ({breach})"),
            Self::NotRun(NotRun::ClockDoesNotMove) => f.write_str("not run: it waits on a clock that does not move"),
            Self::NotRun(NotRun::SharedProcess) => f.write_str("not run: it needs the process to itself"),
            Self::NotRun(NotRun::NoForker) => f.write_str("not run: it forks, and there is no forker"),
            Self::NotRun(NotRun::NoLoaderProbe) => f.write_str("not run: it looks at a loaded library, and there is no loader probe"),
            Self::NotRun(NotRun::NoLoaderSet) => f.write_str("not run: it looks at a set of libraries, and there is no loader set"),
            Self::NotRun(NotRun::NoXdpLink) => f.write_str("not run: it moves frames over a link, and there is no link"),
            Self::Breached(breach) => write!(f, "BREACHED: {breach}"),
            Self::LeftOut(breach) => write!(f, "LEFT OUT, though declared served: {breach}"),
            Self::ServedAfterAll => f.write_str("PASSED, though declared unserved"),
        }
    }
}

/// Every listed case's outcome on one world, in the list's order.
#[derive(Debug)]
pub struct Report {
    outcomes: Vec<(&'static str, Outcome)>,
}

impl Report {
    /// Returns each case's name and its outcome.
    #[must_use]
    pub fn outcomes(&self) -> &[(&'static str, Outcome)] {
        &self.outcomes
    }

    /// Returns the outcome of the case `name`, or `None` for a name that is no listed case.
    #[must_use]
    pub fn outcome(&self, name: &str) -> Option<&Outcome> {
        self.outcomes.iter().find(|(case, _)| *case == name).map(|(_, outcome)| outcome)
    }

    /// Returns the cases that failed: a rule broken, a call left out of a part declared
    /// served, or a pass where the declaration said unserved.
    pub fn failures(&self) -> impl Iterator<Item = (&'static str, &Outcome)> {
        self.outcomes.iter().filter(|(_, outcome)| outcome.is_failure()).map(|(case, outcome)| (*case, outcome))
    }

    /// Returns whether no case failed.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failures().next().is_none()
    }

    /// Returns the names of the cases that passed.
    pub fn passed(&self) -> impl Iterator<Item = &'static str> {
        self.outcomes.iter().filter(|(_, outcome)| matches!(outcome, Outcome::Passed)).map(|(case, _)| *case)
    }

    /// Returns the names of the cases the world does not serve, as it declared.
    pub fn unserved(&self) -> impl Iterator<Item = &'static str> {
        self.outcomes.iter().filter(|(_, outcome)| matches!(outcome, Outcome::Unserved(_))).map(|(case, _)| *case)
    }

    /// Returns the names of the cases that were not run.
    pub fn not_run(&self) -> impl Iterator<Item = &'static str> {
        self.outcomes.iter().filter(|(_, outcome)| matches!(outcome, Outcome::NotRun(_))).map(|(case, _)| *case)
    }
}

/// Writes the counts, then a line for each failure: what a failed assertion prints.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let failures: Vec<String> = self.failures().map(|(case, outcome)| std::format!("\n  {case}: {outcome}")).collect();
        write!(
            f,
            "{} cases: {} passed, {} unserved as declared, {} not run, {} failed",
            self.outcomes.len(),
            self.passed().count(),
            self.unserved().count(),
            self.not_run().count(),
            failures.len()
        )?;
        failures.iter().try_for_each(|line| f.write_str(line))
    }
}
