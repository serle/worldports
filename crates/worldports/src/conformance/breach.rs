//! `Breach`: the rule a world broke, as a conformance case saw it.

use std::{io, string::String};

use thiserror::Error;

use super::ChildEnd;

/// A rule of the contract a world broke, as one conformance case saw it: the case, the call and
/// what the world answered.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Breach {
    /// A call the case makes to set itself up failed, so the rule was not reached. A world that
    /// does not serve the part answers its own refusal here (`Unsupported` from a stand-in).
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
}

impl Breach {
    /// Returns the name of the case that saw the breach.
    #[must_use]
    pub const fn case(&self) -> &'static str {
        match self {
            Self::Setup { case, .. } | Self::Answer { case, .. } | Self::Child { case, .. } => case,
        }
    }

    /// Returns the call that broke the rule, or failed to set the case up; `None` for a child's
    /// end.
    #[must_use]
    pub const fn call(&self) -> Option<&'static str> {
        match self {
            Self::Setup { call, .. } | Self::Answer { call, .. } => Some(call),
            Self::Child { .. } => None,
        }
    }
}
