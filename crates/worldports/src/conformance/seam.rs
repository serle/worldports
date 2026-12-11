//! The seam a simulator offers the simulator-only cases: a run under a seed, its replay, how it
//! ended, and the bounds it states.

use core::{fmt, str::FromStr, time::Duration};
use std::{string::String, vec::Vec};

use thiserror::Error;

use crate::World;

/// A simulator, as the simulator-only cases drive it: it runs a program in one world of its own
/// under a seed, replays a recorded schedule, and says how each run ended.
///
/// A simulator runs the program's threads one at a time, switching only at scheduling points and
/// choosing each switch from the seed. Its scenario (the machine, files, peers and faults it
/// declares) is its own; a case needs none, and builds a peer or a late arrival as a world thread
/// of its program.
///
/// ```
/// use worldports::conformance::{RunEnd, Schedule, Simulator};
///
/// /// Replays a run that did not finish from its printed schedule, and checks it ends the same way.
/// fn replays<S: Simulator>(sim: &S, program: fn(S::World)) -> bool {
///     let end = sim.run(7, program);
///     match &end {
///         RunEnd::Finished => true,
///         RunEnd::Panicked { schedule, .. } | RunEnd::Stopped { schedule, .. } => {
///             let printed = schedule.to_string(); // what a report carries
///             let read: Schedule = printed.parse().expect("a printed schedule reads back");
///             sim.replay(&read, program) == end
///         }
///         _ => false,
///     }
/// }
/// ```
pub trait Simulator {
    /// The world a run's program is given: one per run.
    type World: World;

    /// Runs `program` in a fresh world under `seed`, and returns how the run ended.
    fn run(&self, seed: u64, program: impl FnOnce(Self::World) + Send + 'static) -> RunEnd;

    /// Runs `program` again under the recorded `schedule`, and returns how the run ended: the end
    /// the recorded run had, for the same program.
    fn replay(&self, schedule: &Schedule, program: impl FnOnce(Self::World) + Send + 'static) -> RunEnd;

    /// Returns the real time within which a run that cannot progress ends with a report: the
    /// simulator's stated bound, shorter than a test runner's kill.
    fn report_within(&self) -> Duration;

    /// Returns the simulated time past a run's start beyond which a wait counts as never ending:
    /// the simulator's stated bound, below [`Timestamp::MAX`](crate::Timestamp::MAX).
    fn simulated_time_within(&self) -> Duration;
}

/// How a simulated run ended.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// The program returned, and every thread it started ended.
    Finished,
    /// A world thread panicked.
    Panicked {
        /// The run's seed.
        seed: u64,
        /// The run's schedule, to replay it.
        schedule: Schedule,
        /// The panic's message.
        payload: String,
    },
    /// The run could not progress (a cycle of waits past the simulator's bound, a livelock, a
    /// thread blocked outside the world), or made a call the simulator traps, and was stopped.
    Stopped {
        /// The run's seed.
        seed: u64,
        /// The run's schedule, to replay it.
        schedule: Schedule,
        /// Each thread and the call it was in.
        threads: Vec<StoppedThread>,
        /// Whether a store from a thread outside the run landed at a point no schedule records,
        /// so the schedule does not replay it.
        unreplayable: bool,
    },
}

/// A thread of a stopped run, and the call it was in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoppedThread {
    /// The thread's name.
    pub name: String,
    /// The call, as `part.call` (`"threads.join_by"`).
    pub call: &'static str,
}

/// A run's schedule: the simulator's own record of its choices, opaque here, which replays the
/// run. It prints as hex, the form a report carries, and reads back from it.
///
/// ```
/// use worldports::conformance::Schedule;
///
/// let schedule = Schedule::new(vec![0x5f, 0x00, 0xa1]);
/// assert_eq!(schedule.to_string(), "5f00a1");
/// assert_eq!("5f00a1".parse(), Ok(schedule));
/// assert!("5f0".parse::<Schedule>().is_err());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule(Vec<u8>);

impl Schedule {
    /// Returns the schedule a simulator recorded as `bytes`.
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// Returns the schedule's bytes, as the simulator recorded them.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Prints the schedule's bytes as lowercase hex, two digits a byte.
impl fmt::Display for Schedule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// Reads a schedule from its printed hex, in either case.
impl FromStr for Schedule {
    type Err = ParseScheduleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let digits = s.as_bytes();
        if let Some(offset) = digits.iter().position(|&d| hex(d).is_none()) {
            return Err(ParseScheduleError { offset });
        }
        let (pairs, unpaired) = digits.as_chunks::<2>();
        if !unpaired.is_empty() {
            return Err(ParseScheduleError { offset: digits.len() - 1 });
        }
        // Every digit is hex: the scan above found none that is not.
        Ok(Self(pairs.iter().map(|&[high, low]| (hex(high).unwrap_or(0) << 4) | hex(low).unwrap_or(0)).collect()))
    }
}

/// Returns the value of one hex digit.
fn hex(digit: u8) -> Option<u8> {
    char::from(digit).to_digit(16).and_then(|d| u8::try_from(d).ok())
}

/// Text that is not a printed [`Schedule`]: a character that is not a hex digit, or an odd count of
/// digits.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("not a schedule: no hex pair at byte {offset}")]
pub struct ParseScheduleError {
    offset: usize,
}

impl ParseScheduleError {
    /// Returns the byte offset in the text of the first digit that is wrong or unpaired.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset
    }
}

#[cfg(test)]
mod tests {
    use std::{string::ToString, vec};

    use super::{ParseScheduleError, Schedule};

    #[test]
    fn a_schedule_prints_as_hex_and_reads_back_equal() {
        let schedule = Schedule::new(vec![0x00, 0x0f, 0xa0, 0xff]);
        assert_eq!(schedule.to_string(), "000fa0ff");
        assert_eq!("000fa0ff".parse(), Ok(schedule.clone()));
        assert_eq!("000FA0FF".parse(), Ok(schedule));
        assert_eq!("".parse(), Ok(Schedule::new(vec![])));
        assert_eq!(Schedule::new(vec![7, 9]).as_bytes(), [7, 9]);
    }

    #[test]
    fn text_that_is_not_hex_is_refused_at_its_first_wrong_digit() {
        assert_eq!("0g".parse::<Schedule>(), Err(ParseScheduleError { offset: 1 }));
        assert_eq!("g0".parse::<Schedule>(), Err(ParseScheduleError { offset: 0 }));
        assert_eq!("00zz".parse::<Schedule>(), Err(ParseScheduleError { offset: 2 }));
        assert_eq!("abc".parse::<Schedule>(), Err(ParseScheduleError { offset: 2 }));
        assert_eq!("g0a".parse::<Schedule>(), Err(ParseScheduleError { offset: 0 }), "a wrong digit before an unpaired tail");
        assert_eq!("0g1".parse::<Schedule>(), Err(ParseScheduleError { offset: 1 }));
        assert_eq!("é".parse::<Schedule>().map_err(|e| e.offset()), Err(0));
        assert_eq!(ParseScheduleError { offset: 3 }.to_string(), "not a schedule: no hex pair at byte 3");
    }
}
