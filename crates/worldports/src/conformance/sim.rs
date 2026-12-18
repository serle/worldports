//! The simulator-only cases about whole runs: what every one shares (the runs under a watchdog,
//! the seed check and the replay check), and the deadlock, replay and bounded-report cases.

use core::{fmt, sync::atomic::Ordering::SeqCst, time::Duration};
use std::{
    borrow::ToOwned,
    format,
    io::{self, Write as _},
    println, process,
    string::String,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    vec::Vec,
};

use super::{
    Breach, Program, RunEnd, Schedule, Simulator, StoppedThread,
    case::{Case, SOON},
};
use crate::{AtomicOf, AtomicWord, Clock, JoinHandleOf, MutexOf, Threads, Timestamp, World};

/// The seeds a simulator-only case runs, unless it says otherwise.
pub(super) const SIM_SEEDS: u64 = 8;

/// How long past a simulator's stated [`Simulator::report_within`] a run may go before a case
/// calls it hung.
pub(super) const REPORT_MARGIN: Duration = Duration::from_secs(5);

/// A simulator-only case: its name, which every breach carries, and the simulator it drives.
pub(super) struct SimCase<'s, S> {
    pub(super) name: &'static str,
    sim: &'s S,
}

impl<'s, S: Simulator> SimCase<'s, S> {
    /// Returns the case `name`, driving `sim`.
    pub(super) const fn new(name: &'static str, sim: &'s S) -> Self {
        Self { name, sim }
    }

    /// Returns a breach of `call`, which answered `what`.
    pub(super) fn breach(&self, call: &'static str, what: impl Into<String>) -> Breach {
        Breach::Answer {
            case: self.name,
            call,
            what: what.into(),
        }
    }

    /// Runs `program` under `seed` with `input`, under the watchdog, and returns its end, or a
    /// breach of the run when the end carries another seed.
    pub(super) fn run(&self, seed: u64, program: Program<S::World>, input: &str) -> Result<RunEnd, Breach> {
        let end = within(self.bound(), format!("{}: seed {seed}, {}", self.name, shown(input)), || self.sim.run(seed, program, input));
        if end.seed() == seed {
            Ok(end)
        } else {
            Err(self.breach("Simulator::run", format!("seed {seed}, {}: the end carries seed {}", shown(input), end.seed())))
        }
    }

    /// Runs `program` with `input` under each seed in `0..seeds`: each run must end `Finished`
    /// with `output`.
    pub(super) fn finishes(&self, seeds: u64, program: Program<S::World>, input: &str, output: &str) -> Result<(), Breach> {
        for seed in 0..seeds {
            match self.run(seed, program, input)? {
                RunEnd::Finished { output: said, .. } if said == output => {}
                other => return Err(self.wrong_end(seed, input, &other, &format!("Finished with output {output:?}"))),
            }
        }
        Ok(())
    }

    /// Returns the breach of a run under `seed` with `input` that ended `end`, where the case
    /// wanted `wanted`.
    pub(super) fn wrong_end(&self, seed: u64, input: &str, end: &RunEnd, wanted: &str) -> Breach {
        self.breach("Simulator::run", format!("seed {seed}, {}: ended {end:?}, not {wanted}", shown(input)))
    }

    /// Checks that `end`'s schedule, printed and read back, replays `program` with `input` to
    /// `end` itself.
    pub(super) fn replays(&self, end: &RunEnd, program: Program<S::World>, input: &str) -> Result<(), Breach> {
        let seed = end.seed();
        let read: Result<Schedule, _> = end.schedule().to_string().parse();
        if read.as_ref() != Ok(end.schedule()) {
            return Err(self.breach("Schedule::from_str", format!("seed {seed}: the printed schedule read back as {read:?}")));
        }
        let schedule = read.unwrap_or_else(|_| end.schedule().clone());
        let again = within(self.bound(), format!("{}: the replay of seed {seed}, {}", self.name, shown(input)), || {
            self.sim.replay(&schedule, program, input)
        });
        if again == *end {
            Ok(())
        } else {
            Err(self.breach("Simulator::replay", format!("seed {seed}, {}: the replay ended {again:?}, not as the run did, {end:?}", shown(input))))
        }
    }

    /// Returns how long a run may take before the case calls it hung.
    fn bound(&self) -> Duration {
        self.sim.report_within() + REPORT_MARGIN
    }
}

/// Returns `input` as a breach shows it: quoted when short, else its length.
fn shown(input: &str) -> String {
    if input.len() <= 32 { format!("input {input:?}") } else { format!("a {}-byte input", input.len()) }
}

/// Runs `run` and answers what it returns, aborting the process with a report naming `what` if
/// it has not returned `bound` after it began.
pub(super) fn within<T>(bound: Duration, what: String, run: impl FnOnce() -> T) -> T {
    let ended = Arc::new((Mutex::new(false), Condvar::new()));
    let watch = Arc::clone(&ended);
    thread::spawn(move || {
        let (flag, changed) = &*watch;
        let held = flag.lock().unwrap_or_else(PoisonError::into_inner);
        let (_held, waited) = changed.wait_timeout_while(held, bound, |done| !*done).unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            let _ = writeln!(io::stderr(), "{what}: `Simulator::run` has not returned {bound:?} after it began, past the simulator's own bound");
            process::abort();
        }
    });
    let answer = run();
    let (flag, changed) = &*ended;
    *flag.lock().unwrap_or_else(PoisonError::into_inner) = true;
    changed.notify_all();
    answer
}

/// A handle passed from one world thread to another: put once, taken once.
type Passed<T> = Arc<Mutex<Option<T>>>;

/// Returns an empty slot for a handle.
fn passed<T>() -> Passed<T> {
    Arc::new(Mutex::new(None))
}

/// Puts `value` in `slot`.
fn put<T>(slot: &Passed<T>, value: T) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
}

/// Parks this world thread until `slot` holds a value, and takes it.
fn wait_for<W: World, T>(w: &W, slot: &Passed<T>) -> T {
    loop {
        if let Some(value) = slot.lock().unwrap_or_else(PoisonError::into_inner).take() {
            return value;
        }
        w.threads().park_by(Timestamp::MAX);
    }
}

const DEADLOCK: &str = "threads_sim_deadlock";

/// What thread `b` answers when its timed join of `a` reached its deadline.
const GAVE_UP: &str = "gave up at its deadline";

/// [`threads_sim_deadlock`]'s program: threads `a` and `b` join each other, each with deadline
/// [`Timestamp::MAX`]; with input `"timed"`, `b`'s join has a 1 s deadline, and when it answers
/// `Ok(None)` there `b` hands `a`'s handle back to the program's thread and ends.
fn mutual_join<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(DEADLOCK, w.clock()), w.threads());
    let timed = input == "timed";
    let (for_a, for_b, back) = (passed::<JoinHandleOf<W, String>>(), passed::<JoinHandleOf<W, String>>(), passed());
    let a = {
        let (w, mine) = (w.clone(), Arc::clone(&for_a));
        case.setup(
            "threads.spawn",
            t.spawn("a", move || {
                let mut b = wait_for(&w, &mine);
                match w.threads().join_by(&mut b, Timestamp::MAX) {
                    Ok(Some(Ok(said))) => format!("joined b, which {said}"),
                    other => format!("its join of b answered {other:?}"),
                }
            }),
        )?
    };
    let b = {
        let (w, mine, back, main) = (w.clone(), Arc::clone(&for_b), Arc::clone(&back), t.current());
        case.setup(
            "threads.spawn",
            t.spawn("b", move || {
                let mut a = wait_for(&w, &mine);
                let deadline = if timed { w.clock().now() + Duration::from_secs(1) } else { Timestamp::MAX };
                let joined = w.threads().join_by(&mut a, deadline);
                let early = w.clock().now() < deadline;
                put(&back, a);
                w.threads().unpark(&main);
                match joined {
                    Ok(None) if !early => GAVE_UP.to_owned(),
                    other => format!("answered {other:?} {} its deadline", if early { "before" } else { "at" }),
                }
            }),
        )?
    };
    let (ta, tb) = (t.thread_of(&a), t.thread_of(&b));
    put(&for_a, b);
    put(&for_b, a);
    t.unpark(&ta);
    t.unpark(&tb);
    let mut a = wait_for(&w, &back);
    let joined = t.join_by(&mut a, case.after(SOON));
    let wanted = format!("joined b, which {GAVE_UP}");
    case.ensure(matches!(&joined, Ok(Some(Ok(said))) if *said == wanted), "threads.join_by", || {
        format!("`a` answered {joined:?}, not {wanted:?}")
    })?;
    Ok("joined".to_owned())
}

/// Checks, through a simulator, that a cycle of joins with no deadline ends the run `Stopped`,
/// naming each thread and its join, and that the same cycle with one deadline finishes.
///
/// Threads `a` and `b` join each other, each with deadline [`Timestamp::MAX`]: for each seed in
/// `0..8` the run must end `Stopped` with `threads` exactly `main` in `threads.park_by` (the
/// program's thread, waiting for a handle back), `a` and `b` in `threads.join_by`, and its
/// schedule must replay to the same end. With input `"timed"`, `b`'s join has a 1 s deadline: it
/// answers `Ok(None)` at the deadline, `b` ends, `a`'s join answers `b`'s value, and the run must
/// end `Finished` with output `joined`. Each run is under the watchdog
/// [`threads_sim_cached_wait`](super::threads_sim_cached_wait) describes.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`, and a replay that ends otherwise one of `Simulator::replay`.
pub fn threads_sim_deadlock<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(DEADLOCK, sim);
    let program = Program::new(mutual_join);
    let stuck = [
        StoppedThread::new("main", "threads.park_by"),
        StoppedThread::new("a", "threads.join_by"),
        StoppedThread::new("b", "threads.join_by"),
    ];
    for seed in 0..SIM_SEEDS {
        let end = case.run(seed, program, "")?;
        match &end {
            RunEnd::Stopped { threads, .. } if *threads == stuck => {}
            other => return Err(case.wrong_end(seed, "", other, &format!("Stopped with threads {stuck:?}"))),
        }
        case.replays(&end, program, "")?;
        match case.run(seed, program, "timed")? {
            RunEnd::Finished { output, .. } if output == "joined" => {}
            other => return Err(case.wrong_end(seed, "timed", &other, "Finished with output \"joined\"")),
        }
    }
    Ok(())
}

const REPLAY: &str = "sim_replay";

/// [`sim_replay`]'s program. With input `"finish"`, threads `left` and `right` each append their
/// letter to a string under a world lock three times, yielding between, and the program answers
/// the string, whose order the schedule chose. With input `"stop"`, a thread `parked` parks with
/// no deadline and no unpark, and the program joins it with none.
fn interleave<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(REPLAY, w.clock()), w.threads());
    if input == "stop" {
        let theirs = w.clone();
        let mut parked = case.setup("threads.spawn", t.spawn("parked", move || theirs.threads().park_by(Timestamp::MAX)))?;
        let joined = t.join_by(&mut parked, Timestamp::MAX);
        return Err(case.breach("threads.join_by", format!("answered {joined:?} for a thread parked with no deadline")));
    }
    let order = Arc::new(t.mutex(String::new()));
    let mut workers = Vec::new();
    for (name, letter) in [("left", 'L'), ("right", 'R')] {
        let (theirs, order) = (w.clone(), Arc::clone(&order));
        workers.push(case.setup(
            "threads.spawn",
            t.spawn(name, move || {
                for _ in 0..3 {
                    let t = theirs.threads();
                    let Some(mut held) = t.lock_by(&order, theirs.clock().now() + SOON) else {
                        return false;
                    };
                    held.push(letter);
                    drop(held);
                    t.yield_now();
                }
                true
            }),
        )?);
    }
    for mut h in workers {
        let joined = t.join_by(&mut h, case.after(SOON));
        case.ensure(matches!(joined, Ok(Some(Ok(true)))), "threads.lock_by", || format!("a worker answered {joined:?}, not each lock taken"))?;
    }
    let held = t.lock_by(&order, case.after(SOON));
    held.map(|s| s.clone()).ok_or_else(|| case.breach("threads.lock_by", "answered `None` with no other thread left"))
}

/// Returns whether `order` holds three `L`s and three `R`s, and nothing else.
fn three_of_each(order: &str) -> bool {
    let mut letters: Vec<char> = order.chars().collect();
    letters.sort_unstable();
    letters == ['L', 'L', 'L', 'R', 'R', 'R']
}

/// Checks, through a simulator, that a run's schedule replays to the same end, for a run that
/// stopped and for one that finished, and that the end carries the recorded seed.
///
/// For each seed in `0..8`, a program whose output is the order two threads took a lock in must
/// end `Finished`, and one with a thread parked for ever must end `Stopped`; each end's schedule,
/// printed and read back, must replay to an end equal to it, the seed included.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`, a schedule that does not read back one of `Schedule::from_str`, and a replay
/// whose end differs one of `Simulator::replay`.
pub fn sim_replay<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(REPLAY, sim);
    let program = Program::new(interleave);
    for seed in 0..SIM_SEEDS {
        let finished = case.run(seed, program, "finish")?;
        match &finished {
            RunEnd::Finished { output, .. } if three_of_each(output) => {}
            other => return Err(case.wrong_end(seed, "finish", other, "Finished with three of each letter")),
        }
        case.replays(&finished, program, "finish")?;
        let stopped = case.run(seed, program, "stop")?;
        match &stopped {
            RunEnd::Stopped { threads, .. } if threads.iter().any(|t| t.name == "parked") => {}
            other => return Err(case.wrong_end(seed, "stop", other, "Stopped, naming `parked`")),
        }
        case.replays(&stopped, program, "stop")?;
    }
    Ok(())
}

const BOUNDED: &str = "sim_bounded_report";

/// The seeds [`sim_bounded_report`] runs: each run takes the simulator's real-time bound.
const BOUNDED_SEEDS: u64 = 2;

/// Formats by taking a world lock another thread holds, with no deadline.
struct Locking<'a, W: World> {
    w: &'a W,
    held: &'a MutexOf<W, ()>,
    inside: &'a Passed<()>,
    holder: <W::Threads as Threads>::Thread,
}

impl<W: World> fmt::Display for Locking<'_, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        put(self.inside, ());
        self.w.threads().unpark(&self.holder);
        let t = self.w.threads();
        let taken = t.lock_by(self.held, Timestamp::MAX).is_some();
        write!(f, "{taken}")
    }
}

/// [`sim_bounded_report`]'s program. With input `"poll"`, threads `poll-a` and `poll-b` each bump
/// and read a world counter for ever, so time never moves. With input `"print"`, thread `holder`
/// takes a world lock and then prints, while thread `display` prints a value whose `Display`
/// takes that lock: `display` waits in the world holding std's stdout lock, and `holder` waits
/// for that lock outside the world.
#[expect(clippy::print_stdout, reason = "the case's subject: a wait inside std's stdout lock, and one for it")]
fn stuck<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(BOUNDED, w.clock()), w.threads());
    let mut joined = Vec::new();
    if input == "poll" {
        let count: Arc<AtomicOf<W, u64>> = Arc::new(AtomicWord::new(0));
        for name in ["poll-a", "poll-b"] {
            let count = Arc::clone(&count);
            joined.push(case.setup("threads.spawn", t.spawn(name, move || while count.fetch_add(1, SeqCst) != u64::MAX {}))?);
        }
    } else {
        let (held, inside, holding) = (Arc::new(t.mutex(())), passed::<()>(), passed::<()>());
        let (theirs, lock, seen, ready) = (w.clone(), Arc::clone(&held), Arc::clone(&inside), Arc::clone(&holding));
        let main = t.current();
        let holder = case.setup(
            "threads.spawn",
            t.spawn("holder", move || {
                let t = theirs.threads();
                let guard = t.lock_by(&lock, Timestamp::MAX);
                put(&ready, ());
                t.unpark(&main);
                wait_for(&theirs, &seen);
                println!("holder: {}", guard.is_some());
            }),
        )?;
        wait_for(&w, &holding);
        let (theirs, holder_thread) = (w.clone(), t.thread_of(&holder));
        joined.push(holder);
        joined.push(case.setup(
            "threads.spawn",
            t.spawn("display", move || {
                let shown = Locking {
                    w: &theirs,
                    held: &held,
                    inside: &inside,
                    holder: holder_thread,
                };
                println!("display: {shown}");
            }),
        )?);
    }
    let mut first = joined.swap_remove(0);
    let ended = t.join_by(&mut first, Timestamp::MAX);
    Err(case.breach("threads.join_by", format!("answered {ended:?} for a thread that never ends")))
}

/// Checks, through a simulator, that a run stuck where no world call can show it is reported
/// within the simulator's stated real-time bound, and that the report replays.
///
/// With input `"poll"`, two threads bump a world counter for ever and time never moves; with
/// input `"print"`, one thread waits on a world lock inside a `Display` under `println!`, while
/// the lock's holder waits for std's stdout lock, outside the world. For each seed in `0..2`
/// each run must end `Stopped`, naming the program's threads in start order (`main`, then
/// `poll-a` and `poll-b`, or `holder` in `outside` and `display` in `threads.lock_by`), with the
/// seed, within [`Simulator::report_within`] plus 5 s; its schedule must replay to the same end,
/// stopping where the schedule ends.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`, and a replay that ends otherwise one of `Simulator::replay`. A run that does
/// not end within the bound aborts the process with a report.
pub fn sim_bounded_report<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(BOUNDED, sim);
    let program = Program::new(stuck);
    for seed in 0..BOUNDED_SEEDS {
        for input in ["poll", "print"] {
            let end = case.run(seed, program, input)?;
            let named = |threads: &[StoppedThread]| -> bool {
                let names: Vec<&str> = threads.iter().map(|t| t.name.as_str()).collect();
                match input {
                    "poll" => names == ["main", "poll-a", "poll-b"],
                    _ => names == ["main", "holder", "display"] && threads[1].call == "outside" && threads[2].call == "threads.lock_by",
                }
            };
            match &end {
                RunEnd::Stopped { threads, .. } if named(threads) => {}
                other => return Err(case.wrong_end(seed, input, other, "Stopped, naming the program's threads")),
            }
            case.replays(&end, program, input)?;
        }
    }
    Ok(())
}
