//! `Command`: what a child runs, as a plain value with public fields, and `ChildFd`, a
//! descriptor handed to a child at a number.

use core::{fmt, time::Duration};
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, vec::Vec};

use super::Processes;
use crate::world::{AsDescriptor, Pgid, Signal};

/// What a child runs: the program, its arguments, environment, directory and standard streams,
/// its process group, its parent-death signal, and how long its handle's drop waits for it.
///
/// A program writes the fields it cares about and takes the rest from [`Command::new`]:
///
/// ```
/// use worldports::{Command, Stdio};
///
/// let cmd = Command {
///     args: vec!["--date=2026-12-10".into(), "--underlying=SPXW".into()],
///     stdout: Stdio::Null, // nothing to read, so nothing can fill a pipe
///     ..Command::new("spx-snapshot")
/// };
/// assert_eq!(cmd.stdin, Stdio::Inherit);
/// ```
///
/// With the `serde` feature it is read from YAML, key for key:
///
/// ```yaml
/// program: spx-snapshot
/// args: [--date=2026-12-10, --underlying=SPXW]
/// env: { clear: true, set: { TZ: America/Chicago, PATH: /usr/local/bin:/usr/bin } }
/// stdout: null
/// process_group: new
/// parent_death_signal: TERM
/// drop_within: 250ms
/// ```
///
/// The program is run directly, never through a shell, so no argument is ever parsed as a
/// command line.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Command {
    /// A path, or a name with no `/`, searched on the `PATH` of the child's environment.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "text::os_string"))]
    pub program: OsString,
    /// The arguments after the program's name.
    #[cfg_attr(feature = "serde", serde(default, deserialize_with = "text::os_strings"))]
    pub args: Vec<OsString>,
    /// The environment, from the world's.
    #[cfg_attr(feature = "serde", serde(default))]
    pub env: CommandEnv,
    /// The directory the child starts in; `None`: the parent's.
    #[cfg_attr(feature = "serde", serde(default))]
    pub cwd: Option<PathBuf>,
    /// Descriptor 0.
    #[cfg_attr(feature = "serde", serde(default))]
    pub stdin: Stdio,
    /// Descriptor 1.
    #[cfg_attr(feature = "serde", serde(default))]
    pub stdout: Stdio,
    /// Descriptor 2.
    #[cfg_attr(feature = "serde", serde(default))]
    pub stderr: Stdio,
    /// The process group the child joins.
    #[cfg_attr(feature = "serde", serde(default))]
    pub process_group: ProcessGroup,
    /// The signal the child gets when the *thread* that spawned it ends (`prctl(2)`'s
    /// `PR_SET_PDEATHSIG`); `None`: none.
    #[cfg_attr(feature = "serde", serde(default, deserialize_with = "text::signal"))]
    pub parent_death_signal: Option<Signal>,
    /// How long dropping the child's handle waits for it to end after killing it: 1 s.
    #[cfg_attr(feature = "serde", serde(default = "text::one_second", deserialize_with = "text::duration"))]
    pub drop_within: Duration,
}

impl Command {
    /// The drop's bound when none is given: one second.
    pub const DROP_WITHIN: Duration = Duration::from_secs(1);

    /// Returns a command that runs `program` with no arguments, the world's environment, the
    /// parent's directory, standard streams and process group, no parent-death signal, and a
    /// drop bound of [`Command::DROP_WITHIN`].
    #[must_use]
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: CommandEnv::default(),
            cwd: None,
            stdin: Stdio::Inherit,
            stdout: Stdio::Inherit,
            stderr: Stdio::Inherit,
            process_group: ProcessGroup::Inherit,
            parent_death_signal: None,
            drop_within: Self::DROP_WITHIN,
        }
    }
}

/// A child's environment: the world's (or none, with `clear`), with `set` added and `remove`
/// taken away.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct CommandEnv {
    /// Starts from no variables, not the world's.
    pub clear: bool,
    /// Variables set, over the starting ones.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "text::os_map"))]
    pub set: BTreeMap<OsString, OsString>,
    /// Variables removed from the starting ones.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "text::os_strings"))]
    pub remove: Vec<OsString>,
}

impl CommandEnv {
    /// Returns the child's variables, starting from `world`'s, sorted by name.
    #[must_use]
    pub fn resolve(&self, world: Vec<(OsString, OsString)>) -> BTreeMap<OsString, OsString> {
        let mut vars: BTreeMap<OsString, OsString> = if self.clear { BTreeMap::new() } else { world.into_iter().collect() };
        for name in &self.remove {
            vars.remove(name);
        }
        vars.extend(self.set.iter().map(|(k, v)| (k.clone(), v.clone())));
        vars
    }
}

/// Where one of a child's standard streams goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Stdio {
    /// The parent's own descriptor.
    #[default]
    Inherit,
    /// `/dev/null`.
    Null,
    /// A new pipe, whose other end the spawn answers in [`ChildPipes`](super::ChildPipes).
    Pipe,
}

/// The process group a child joins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ProcessGroup {
    /// The parent's.
    #[default]
    Inherit,
    /// A group of its own, which it leads.
    New,
    /// An existing group, in the parent's session.
    Join(#[cfg_attr(feature = "serde", serde(deserialize_with = "text::pgid"))] Pgid),
}

/// A descriptor handed to a child or a worker, and the number it finds it at: 3 or above, each
/// number once.
///
/// The number is part of the contract between parent and child (a socket-activated server reads
/// its listener at 3), so the parent states it, never an order. The borrow is `Sync`, so a
/// request holding it stays `Send`.
pub struct ChildFd<'d, P: Processes> {
    /// A descriptor the world makes passable to `P`.
    pub fd: &'d (dyn AsDescriptor<P> + Sync),
    /// Where the child finds it.
    pub number: u32,
}

impl<P: Processes> Clone for ChildFd<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: Processes> Copy for ChildFd<'_, P> {}

impl<P: Processes> fmt::Debug for ChildFd<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildFd").field("number", &self.number).finish_non_exhaustive()
    }
}

/// The YAML forms: text for the operating system's strings, a signal's name, and a duration
/// with its unit.
#[cfg(feature = "serde")]
pub(crate) mod text {
    use core::time::Duration;
    use std::{collections::BTreeMap, ffi::OsString, string::String, vec::Vec};

    use serde::{Deserialize, Deserializer, de::Error};

    use crate::world::{Pgid, Signal};

    pub(super) fn os_string<'de, D: Deserializer<'de>>(d: D) -> Result<OsString, D::Error> {
        String::deserialize(d).map(OsString::from)
    }

    pub(super) fn os_strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<OsString>, D::Error> {
        Vec::<String>::deserialize(d).map(|v| v.into_iter().map(OsString::from).collect())
    }

    pub(super) fn os_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<OsString, OsString>, D::Error> {
        BTreeMap::<String, String>::deserialize(d).map(|m| m.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }

    pub(super) fn signal<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Signal>, D::Error> {
        Option::<String>::deserialize(d)?.map(|s| s.parse().map_err(D::Error::custom)).transpose()
    }

    pub(super) fn pgid<'de, D: Deserializer<'de>>(d: D) -> Result<Pgid, D::Error> {
        let n = i32::deserialize(d)?;
        Pgid::from_raw(n).ok_or_else(|| D::Error::custom(format_args!("{n} is not a process group: an ID is positive")))
    }

    pub(super) const fn one_second() -> Duration {
        super::Command::DROP_WITHIN
    }

    pub(crate) fn duration<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        let text = String::deserialize(d)?;
        parse_duration(&text).ok_or_else(|| D::Error::custom(format_args!("`{text}` is not a duration: a whole number and a unit, ns, us, ms, s, m or h")))
    }

    /// `250ms`, `1s`, `2m`: a whole number and its unit.
    pub(super) fn parse_duration(text: &str) -> Option<Duration> {
        let digits = text.find(|c: char| !c.is_ascii_digit())?;
        let (n, unit) = text.split_at(digits);
        let n: u64 = n.parse().ok()?;
        Some(match unit.trim() {
            "ns" => Duration::from_nanos(n),
            "us" => Duration::from_micros(n),
            "ms" => Duration::from_millis(n),
            "s" => Duration::from_secs(n),
            "m" => Duration::from_secs(n.checked_mul(60)?),
            "h" => Duration::from_secs(n.checked_mul(3600)?),
            _ => return None,
        })
    }

    #[cfg(test)]
    mod tests {
        use core::time::Duration;

        use super::parse_duration;

        #[test]
        fn durations_read_with_their_unit() {
            assert_eq!(parse_duration("250ms"), Some(Duration::from_millis(250)));
            assert_eq!(parse_duration("2m"), Some(Duration::from_secs(120)));
            assert_eq!(parse_duration("1"), None);
            assert_eq!(parse_duration("ms"), None);
            assert_eq!(parse_duration("3 days"), None);
        }
    }
}
