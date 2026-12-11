//! The seam a simulator offers the simulator-only cases: a program, a run of it under a seed with
//! an input, its replay, how it ended, and the bounds the simulator states.

use core::{any::Any, fmt, str::FromStr, time::Duration};
use std::{borrow::ToOwned, string::String, vec::Vec};

use thiserror::Error;

use super::Breach;
use crate::{Signal, World};

/// A simulated run's program: the function a run calls with its world and its input. (This is
/// not an executable, which is `Command::program`.)
///
/// It captures nothing, so a simulator that runs it in another process can name it there. It
/// reads nothing its caller set up before the run: a static, an environment variable, a
/// thread-local or a descriptor is not there when the run is a re-exec. What the caller wants it
/// to know travels as the run's input, text the simulator hands it unchanged. It answers what it
/// observed, as text a case compares, or the breach it saw.
///
/// ```
/// use worldports::{World, conformance::{Breach, Program, RunEnd, Simulator}};
///
/// /// Echoes its input: the smallest program that reads one.
/// fn echo<W: World>(_w: W, input: &str) -> Result<String, Breach> {
///     Ok(input.to_owned())
/// }
///
/// /// Runs `echo` under seed 7, and returns whether it answered its input.
/// fn echoes<S: Simulator>(sim: &S) -> bool {
///     matches!(sim.run(7, Program::new(echo), "SPX"), RunEnd::Finished { output, .. } if output == "SPX")
/// }
/// ```
///
/// A closure that captures nothing is a program too; one that captures is not:
///
/// ```compile_fail,E0308
/// use worldports::conformance::Program;
///
/// let strike = String::from("4500");
/// let _: Program<u8> = Program::new(move |_, _| Ok(strike.clone()));
/// ```
pub struct Program<W> {
    run: fn(W, &str) -> Result<String, Breach>,
}

impl<W> Program<W> {
    /// Returns the program that calls `run`.
    #[must_use]
    pub const fn new(run: fn(W, &str) -> Result<String, Breach>) -> Self {
        Self { run }
    }

    /// Returns the function, which a simulator calls, or names in another process by its address.
    #[must_use]
    pub const fn as_fn(self) -> fn(W, &str) -> Result<String, Breach> {
        self.run
    }

    /// Calls the program with `world` and `input`, and returns its answer.
    ///
    /// ```
    /// use worldports::conformance::Program;
    ///
    /// let program: Program<u16> = Program::new(|strike, input| Ok(format!("{input} {strike}")));
    /// assert_eq!(program.call(4500, "SPX").ok(), Some("SPX 4500".to_owned()));
    /// ```
    ///
    /// # Errors
    ///
    /// The breach the program saw.
    #[inline]
    pub fn call(self, world: W, input: &str) -> Result<String, Breach> {
        (self.run)(world, input)
    }
}

// By hand: a derive would demand `W: Clone`.
impl<W> Clone for Program<W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<W> Copy for Program<W> {}

/// Shows the function's address: `Program(0x5581..)`.
impl<W> fmt::Debug for Program<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Program({:p})", self.run)
    }
}

/// A simulator, as the simulator-only cases drive it: it runs a program in one world of its own
/// under a seed, replays a recorded schedule, and says how each run ended.
///
/// A simulator runs the program's threads one at a time, switching only at scheduling points and
/// choosing each switch from the seed. Its scenario (the machine, files, peers and faults it
/// declares) is its own; a case needs none, and builds a peer or a late arrival as a world thread
/// of its program.
///
/// ```
/// use worldports::conformance::{Program, Schedule, Simulator};
///
/// /// Replays a run from its printed schedule, and checks it ends the same way.
/// fn replays<S: Simulator>(sim: &S, program: Program<S::World>, input: &str) -> bool {
///     let end = sim.run(7, program, input);
///     let read: Schedule = end.schedule().to_string().parse().expect("a printed schedule reads back");
///     sim.replay(&read, program, input) == end
/// }
/// ```
pub trait Simulator {
    /// The world a run's program is given: one per run.
    type World: World;

    /// Runs `program` in a fresh world under `seed`, handing it `input`, and returns how the run
    /// ended.
    ///
    /// The program's environment is the simulator's: the call forwards none of the caller's
    /// environment variables, working directory or descriptors.
    ///
    /// # Panics
    ///
    /// If the run cannot be started (its process, files or listener), a fault of the simulator's
    /// environment and not an end of the run; and if `input` is longer than
    /// [`longest_input`](Self::longest_input), naming the bound.
    fn run(&self, seed: u64, program: Program<Self::World>, input: &str) -> RunEnd;

    /// Runs `program` again with `input` under the recorded `schedule`, and returns how the run
    /// ended: the recorded run's end, for the same program and input. A replay that departs from
    /// the schedule, or runs past its last entry, is stopped there and answers
    /// [`RunEnd::Stopped`], which then differs from the recorded end. The end
    /// carries the recorded run's seed, so a simulator's schedule encodes its seed.
    ///
    /// # Panics
    ///
    /// As [`run`](Self::run); if `schedule` is not one this simulator recorded; and, where the
    /// simulator's schedule records them, if `program` or `input` is not the recorded run's (a
    /// simulator that does not record them replays, and answers the end the replay reached).
    fn replay(&self, schedule: &Schedule, program: Program<Self::World>, input: &str) -> RunEnd;

    /// Returns the real time within which a run that cannot progress ends with a report: the
    /// simulator's stated bound, shorter than a test runner's kill.
    fn report_within(&self) -> Duration;

    /// Returns the simulated time past a run's start beyond which a wait counts as never ending:
    /// the simulator's stated bound, below [`Timestamp::MAX`](crate::Timestamp::MAX).
    fn simulated_time_within(&self) -> Duration;

    /// Returns the longest input, in bytes, that a run carries: at least 64 KiB, the floor every
    /// simulator meets. The default answers the floor.
    fn longest_input(&self) -> usize {
        INPUT_FLOOR
    }
}

/// The longest input every simulator carries: 64 KiB, under Linux's limit on one `argv` or
/// environment string, so a simulator that passes the input through `execve` meets it.
pub(super) const INPUT_FLOOR: usize = 64 * 1024;

/// How a simulated run ended. Every end carries the run's seed and schedule.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// The program answered `Ok(output)`, and every thread it started ended.
    Finished {
        /// The run's seed.
        seed: u64,
        /// The run's schedule, to replay it.
        schedule: Schedule,
        /// What the program answered.
        output: String,
    },
    /// The program answered `Err(breach)`, and every thread it started ended.
    Failed {
        /// The run's seed.
        seed: u64,
        /// The run's schedule, to replay it.
        schedule: Schedule,
        /// The breach, printed (`breach.to_string()`).
        message: String,
    },
    /// A panic escaped the program, or the run aborted (a double panic, `panic = "abort"`).
    ///
    /// A panic in another world thread is that thread's `join` answer, as on `Host`. The run ends
    /// at the panic and waits for no other thread.
    Panicked {
        /// The run's seed.
        seed: u64,
        /// The run's schedule, to replay it.
        schedule: Schedule,
        /// The panic's payload as std's hook prints it ([`panic_text`]): its `&str` or `String`,
        /// or `Box<dyn Any>` for any other. After an abort, the payload of the panic that began
        /// it.
        payload: String,
    },
    /// The simulator stopped the run: it could not progress (a cycle of waits past the
    /// simulator's bound, a livelock, a thread blocked outside the world), it made a call the
    /// simulator traps, or, in a replay, it departed from its schedule (the next recorded thread
    /// was not runnable, or the run reached a point past the recording's last entry).
    ///
    /// The report's kind, and for a departure its point, are in the end's
    /// [`Schedule`](RunEnd::schedule).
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
    /// The run's process was killed by a signal it did not handle: a fault, one it had blocked,
    /// or a `SIGKILL` from outside the run (the OOM killer, a user's `kill`).
    ///
    /// An abort that a panic began is [`Panicked`](Self::Panicked); a `SIGABRT` with no panic
    /// (a C library's `abort`) is `Crashed`. A replay of a run killed from outside cannot
    /// reproduce the kill: it ends [`Stopped`](Self::Stopped) where the recording ends.
    Crashed {
        /// The run's seed.
        seed: u64,
        /// The run's schedule, to replay it.
        schedule: Schedule,
        /// The signal that killed it.
        signal: Signal,
        /// Each thread and the call it was in.
        threads: Vec<StoppedThread>,
    },
}

impl RunEnd {
    /// Returns the run's seed.
    #[must_use]
    pub const fn seed(&self) -> u64 {
        match self {
            Self::Finished { seed, .. } | Self::Failed { seed, .. } | Self::Panicked { seed, .. } | Self::Stopped { seed, .. } | Self::Crashed { seed, .. } => *seed,
        }
    }

    /// Returns the run's schedule, to replay it.
    #[must_use]
    pub const fn schedule(&self) -> &Schedule {
        match self {
            Self::Finished { schedule, .. } | Self::Failed { schedule, .. } | Self::Panicked { schedule, .. } | Self::Stopped { schedule, .. } | Self::Crashed { schedule, .. } => schedule,
        }
    }
}

/// Returns a panic's payload as std's panic hook prints it.
///
/// That is the `&str` or `String` it carries, or `Box<dyn Any>` for any other. A simulator
/// answers [`RunEnd::Panicked`]'s payload with it, so every simulator renders one panic alike.
///
/// ```
/// use std::panic::catch_unwind;
///
/// use worldports::conformance::panic_text;
///
/// let payload = catch_unwind(|| panic!("SPX strike {}", 4500)).expect_err("it panics");
/// assert_eq!(panic_text(&*payload), "SPX strike 4500");
/// assert_eq!(panic_text(&7_u8), "Box<dyn Any>");
/// ```
#[must_use]
pub fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "Box<dyn Any>".to_owned())
}

/// A thread of a stopped or crashed run, and the call it was in. A run's threads are listed in
/// the order they started, the program's own thread first.
///
/// ```
/// use worldports::conformance::StoppedThread;
///
/// let t = StoppedThread::new("a", "threads.join_by");
/// assert_eq!((t.name.as_str(), t.call.as_str()), ("a", "threads.join_by"));
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoppedThread {
    /// The thread's name: the one it was spawned with (empty for an unnamed spawn), or `main` for
    /// the program's own thread.
    pub name: String,
    /// Where it was: `part.call` in a world call (`"threads.join_by"`); `trap.<name>` stopped by
    /// the runtime trap, named by the system call's x86-64 name, the instruction's mnemonic, or
    /// `vdso` for a read of the vDSO's data (`"trap.clone3"`, `"trap.rdtsc"`, `"trap.vdso"`); or
    /// `outside`, in its own code or a call the world does not own (computing, or blocked outside
    /// the world). glibc's `fork` and std's spawn may reach `clone` or `clone3`, so a case
    /// matches that family by prefix (`starts_with("trap.clone")`).
    pub call: String,
}

impl StoppedThread {
    /// Returns the thread `name`, stopped in `call`.
    #[must_use]
    pub fn new(name: impl Into<String>, call: impl Into<String>) -> Self {
        Self { name: name.into(), call: call.into() }
    }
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
#[derive(Clone, PartialEq, Eq)]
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

/// Prints the schedule's length and a digest of all its bytes (FNV-1a, 64 bits), on one line:
/// `Schedule { len: 18433, digest: 9c3e5a0f1b2d4e67 }`. Two schedules that print alike are, in
/// practice, equal; the full form is [`Display`](fmt::Display)'s.
impl fmt::Debug for Schedule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Schedule {{ len: {}, digest: {:016x} }}", self.0.len(), fnv1a(&self.0))
    }
}

/// Returns the 64-bit FNV-1a digest of `bytes`.
pub(super) fn fnv1a(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    bytes.iter().fold(OFFSET, |h, &b| (h ^ u64::from(b)).wrapping_mul(PRIME))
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
mod tests;
