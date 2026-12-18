//! `Breach`: the rule a world broke, as a conformance case saw it.

use std::{io, string::String};

use thiserror::Error;

use super::{ChildEnd, Incoherence};

/// A rule of the contract a world broke, as one conformance case saw it: the case, the call and
/// what the world answered.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Breach {
    /// A call the case needs failed, so the rule was not reached. A world that does not serve
    /// the call answers its own refusal here (`Unsupported` from a stand-in or from the
    /// contract's default), whichever call of the case it is: [`Breach::is_unserved`].
    #[error("{case}: setting up, `{call}` failed: {source}")]
    Setup {
        /// The case.
        case: &'static str,
        /// The call that failed, as `part.call`.
        call: &'static str,
        /// What it answered.
        #[source]
        source: io::Error,
    },
    /// A call answered other than the contract says.
    #[error("{case}: `{call}` {what}")]
    Answer {
        /// The case.
        case: &'static str,
        /// The call, as `part.call`.
        call: &'static str,
        /// What it answered, against what the contract says, in words.
        what: String,
    },
    /// The check the case runs in a forked child did not pass.
    #[error("{case}: the check in the forked child ended {end:?}")]
    Child {
        /// The case.
        case: &'static str,
        /// How the child ended.
        end: ChildEnd,
    },
    /// The world's loader broke one of `Loader`'s coherence rules, which are about several
    /// answers at once and so name no one call.
    #[error("{case}: {source}")]
    Incoherent {
        /// The case.
        case: &'static str,
        /// The rule, and what the loader answered.
        #[source]
        source: Incoherence,
    },
}

impl Breach {
    /// Returns the name of the case that saw the breach.
    #[must_use]
    pub const fn case(&self) -> &'static str {
        match self {
            Self::Setup { case, .. } | Self::Answer { case, .. } | Self::Child { case, .. } | Self::Incoherent { case, .. } => case,
        }
    }

    /// Returns whether the world does not serve what the case needs: a [`Breach::Setup`] whose
    /// call answered `Unsupported`, as a stand-in and the contract's default for a call do.
    ///
    /// A world that serves a subset of the contract expects this of the cases outside its
    /// subset, and any other breach is a rule it broke.
    ///
    /// ```
    /// use std::io;
    ///
    /// use worldports::conformance::Breach;
    ///
    /// let unserved = Breach::Setup { case: "pipe_round_trip", call: "processes.spawn", source: io::ErrorKind::Unsupported.into() };
    /// assert!(unserved.is_unserved());
    /// let failed = Breach::Setup { case: "fs_round_trip", call: "fs.write", source: io::ErrorKind::StorageFull.into() };
    /// assert!(!failed.is_unserved());
    /// ```
    #[must_use]
    pub fn is_unserved(&self) -> bool {
        matches!(self, Self::Setup { source, .. } if source.kind() == io::ErrorKind::Unsupported)
    }

    /// Returns the call that broke the rule, or failed to set the case up; `None` for a child's
    /// end.
    #[must_use]
    pub const fn call(&self) -> Option<&'static str> {
        match self {
            Self::Setup { call, .. } | Self::Answer { call, .. } => Some(call),
            Self::Child { .. } | Self::Incoherent { .. } => None,
        }
    }
}
