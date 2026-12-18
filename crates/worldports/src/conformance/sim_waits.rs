//! The simulator-only cases about waits, spins and the moves of simulated time between them: a
//! cycle of timed locks, a lost wake, spinners, a late arrival, a lock handed to a poller, and
//! the runs that can only be reported.

use core::{
    fmt::{self, Debug},
    num::NonZeroUsize,
    sync::atomic::Ordering::SeqCst,
    time::Duration,
};
use std::{borrow::ToOwned, format, println, process::Command, string::String, sync::Arc, vec::Vec};

use super::{
    Breach, Program, RunEnd, Simulator,
    case::{Case, LATE, SOON, WAIT},
    sim::{SIM_SEEDS, SimCase},
};
use crate::{AtomicBoolOf, AtomicFlag, AtomicOf, AtomicWord, BarrierOf, Clock, JoinHandleOf, MutexOf, Net, Random, Threads, Timestamp, World};

/// The seeds a case runs whose program must finish under every interleaving.
const EVERY_SEED: u64 = 200;

/// Joins `h`, a thread that ends, and returns its value.
fn joined<W: World, R: Send + Debug + 'static>(w: &W, case: &Case<W::Clock>, mut h: JoinHandleOf<W, R>) -> Result<R, Breach> {
    match w.threads().join_by(&mut h, case.after(SOON)) {
        Ok(Some(Ok(value))) => Ok(value),
        other => Err(case.breach("threads.join_by", format!("answered {other:?} for a thread that ends"))),
    }
}

/// Returns a world flag two threads share, starting at `set`.
fn flag<W: World>(set: bool) -> Arc<AtomicBoolOf<W>> {
    Arc::new(AtomicFlag::new(set))
}

const BACKOFF: &str = "threads_sim_cycle_backoff";

/// The output [`threads_sim_cycle_backoff`]'s program answers.
const BACKED_OFF: &str = "both gave up at their deadlines, and both completed";

/// How often a thread of [`back_off`] retries before it calls the pair of locks never free.
const TRIES: u32 = 64;

/// One thread of [`back_off`]: takes its first lock, waits for the other thread to hold its own,
/// and asks for the second with a deadline, which must pass; once both have their answer it
/// drops the first, waits a drawn delay and retries until it holds both.
fn cross<W: World>(w: &W, locks: &(MutexOf<W, ()>, MutexOf<W, ()>), both: &BarrierOf<W>, flipped: bool) -> Result<(), String> {
    let (t, clock) = (w.threads(), w.clock());
    let (first, second) = if flipped { (&locks.1, &locks.0) } else { (&locks.0, &locks.1) };
    let held = t.lock_by(first, clock.now() + SOON).ok_or("its first lock was never free")?;
    t.barrier_wait_by(both, clock.now() + SOON).ok_or("the other thread never held its first lock")?;
    let deadline = clock.now() + WAIT;
    let crossed = t.lock_by(second, deadline);
    let (taken, early) = (crossed.is_some(), clock.now() < deadline);
    drop(crossed);
    // Kept until the other thread has its answer too: its last look at the deadline must not
    // find this lock free.
    let answered = t.barrier_wait_by(both, clock.now() + SOON);
    drop(held);
    answered.ok_or("the other thread's second lock never answered")?;
    if taken || early {
        return Err(format!("its second lock, held by the other thread, answered taken: {taken}, before its deadline: {early}"));
    }
    for _ in 0..TRIES {
        let drawn = w.random().next_u64().map_err(|e| format!("`random.next_u64` answered {e}"))?;
        clock.sleep_by(clock.now() + Duration::from_micros(drawn % 4000));
        let held = t.lock_by(first, clock.now() + SOON).ok_or("its first lock was never free again")?;
        if t.lock_by(second, clock.now() + WAIT).is_some() {
            return Ok(());
        }
        drop(held);
    }
    Err(format!("it never held both locks in {TRIES} tries"))
}

/// [`threads_sim_cycle_backoff`]'s program: threads `left` and `right` take two world locks in
/// opposite orders, each with a deadline on its second.
fn back_off<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(BACKOFF, w.clock()), w.threads());
    let locks = Arc::new((t.mutex(()), t.mutex(())));
    let both = Arc::new(t.barrier(NonZeroUsize::MIN.saturating_add(1)));
    let mut workers = Vec::new();
    for (name, flipped) in [("left", false), ("right", true)] {
        let (theirs, locks, both) = (w.clone(), Arc::clone(&locks), Arc::clone(&both));
        workers.push((name, case.setup("threads.spawn", t.spawn(name, move || cross(&theirs, &locks, &both, flipped)))?));
    }
    for (name, h) in workers {
        let ended = joined(&w, &case, h)?;
        case.ensure(ended.is_ok(), "threads.lock_by", || format!("`{name}`: {}", ended.err().unwrap_or_default()))?;
    }
    Ok(BACKED_OFF.to_owned())
}

/// Checks, through a simulator, that a cycle of timed waits ends at its deadlines, as on the real
/// system, and that the program's back-off path then runs.
///
/// Threads `left` and `right` each hold one of two world locks and ask for the other with a
/// deadline 40 ms ahead, keeping its own until both have answered: each must answer `None` no
/// sooner than its deadline. Each then drops its lock, sleeps a delay drawn from the world's
/// randomness, and retries until it holds both. For each seed in `0..200` the run must end
/// `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`, and a `Failed` end carries the program's own breach.
pub fn threads_sim_cycle_backoff<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(BACKOFF, sim).finishes(EVERY_SEED, Program::new(back_off), "", BACKED_OFF)
}

const LOST_WAKE: &str = "threads_sim_lost_wake_timeout";

/// The output [`threads_sim_lost_wake_timeout`]'s program answers.
const TIMED_OUT: &str = "the park with no unpark answered at its deadline";

/// [`threads_sim_lost_wake_timeout`]'s program: thread `sleeper` parks twice, and the one unpark
/// it is sent is used up by the first park.
fn lost_wake<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(LOST_WAKE, w.clock()), w.threads());
    let woke = flag::<W>(false);
    let (theirs, seen, main) = (w.clone(), Arc::clone(&woke), t.current());
    let sleeper = case.setup(
        "threads.spawn",
        t.spawn("sleeper", move || {
            let (t, clock) = (theirs.threads(), theirs.clock());
            let first = t.park_by(clock.now() + SOON);
            seen.store(true, SeqCst);
            t.unpark(&main);
            let deadline = clock.now() + WAIT;
            let second = t.park_by(deadline);
            (first, second, clock.now() >= deadline)
        }),
    )?;
    t.unpark(&t.thread_of(&sleeper));
    while !woke.load(SeqCst) {
        case.ensure(t.park_by(case.after(SOON)).is_some(), "threads.unpark", || "the sleeper never woke from its first park".into())?;
    }
    let parks = joined(&w, &case, sleeper)?;
    case.ensure(parks == (Some(()), None, true), "threads.park_by", || {
        format!("the two parks and \"at its deadline\" answered {parks:?}, not an unpark, then `None` at the deadline")
    })?;
    Ok(TIMED_OUT.to_owned())
}

/// Checks, through a simulator, that a park whose wake never comes answers `None` at its
/// deadline, and the run goes on.
///
/// Thread `sleeper` parks, is unparked once, and parks again with a deadline 40 ms ahead while
/// the program's thread waits in a join: with nothing else due, the second park must answer
/// `None` no sooner than its deadline. For each seed in `0..8` the run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_lost_wake_timeout<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(LOST_WAKE, sim).finishes(SIM_SEEDS, Program::new(lost_wake), "", TIMED_OUT)
}

const SPIN_FAIR: &str = "threads_sim_spin_fair";

/// The output [`threads_sim_spin_fair`]'s program answers.
const SAW_THE_FLAG: &str = "the spinner saw the flag";

/// [`threads_sim_spin_fair`]'s program: thread `spinner` spins until thread `setter` sets a flag.
fn spin_for_flag<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(SPIN_FAIR, w.clock()), w.threads());
    let set = flag::<W>(false);
    let (theirs, seen) = (w.clone(), Arc::clone(&set));
    let spinner = case.setup(
        "threads.spawn",
        t.spawn("spinner", move || {
            while !seen.load(SeqCst) {
                theirs.threads().spin_hint();
            }
        }),
    )?;
    let setter = case.setup("threads.spawn", t.spawn("setter", move || set.store(true, SeqCst)))?;
    joined(&w, &case, setter)?;
    joined(&w, &case, spinner)?;
    Ok(SAW_THE_FLAG.to_owned())
}

/// Checks, through a simulator, that a thread spinning for a flag does not keep the thread that
/// sets it from running.
///
/// Thread `spinner` loads a world flag and hints until it is set; thread `setter` sets it. For
/// each seed in `0..200` the run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_spin_fair<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(SPIN_FAIR, sim).finishes(EVERY_SEED, Program::new(spin_for_flag), "", SAW_THE_FLAG)
}

const BLOCKED_OUTSIDE: &str = "threads_sim_blocked_outside";

/// The output [`threads_sim_blocked_outside`]'s program answers.
const PRINTED: &str = "both threads printed";

/// Formats by loading a world atomic.
struct Loading<'a, W: World>(&'a AtomicOf<W, u64>);

impl<W: World> fmt::Display for Loading<'_, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.load(SeqCst))
    }
}

/// [`threads_sim_blocked_outside`]'s program: threads `print-a` and `print-b` each print, three
/// times, a value whose `Display` loads a world atomic the other bumps.
#[expect(clippy::print_stdout, reason = "the case's subject: a world value formatted inside std's stdout lock")]
fn print_a_word<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(BLOCKED_OUTSIDE, w.clock()), w.threads());
    let level: Arc<AtomicOf<W, u64>> = Arc::new(AtomicWord::new(4500));
    let mut printers = Vec::new();
    for name in ["print-a", "print-b"] {
        let level = Arc::clone(&level);
        printers.push(case.setup(
            "threads.spawn",
            t.spawn(name, move || {
                for _ in 0..3 {
                    println!("{name}: SPX {}", Loading::<W>(&level));
                    level.fetch_add(1, SeqCst);
                }
            }),
        )?);
    }
    for h in printers {
        joined(&w, &case, h)?;
    }
    Ok(PRINTED.to_owned())
}

/// Checks, through a simulator, that formatting a world value is no scheduling point.
///
/// Two threads each print a value whose `Display` loads a world atomic. `println!` holds std's
/// stdout lock while the `Display` runs, so a simulator that switched threads at that load would
/// leave the other thread waiting for the lock outside the world. For each seed in `0..200` the
/// run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_blocked_outside<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(BLOCKED_OUTSIDE, sim).finishes(EVERY_SEED, Program::new(print_a_word), "", PRINTED)
}

const EVENT: &str = "threads_sim_event";

/// The output [`threads_sim_event`]'s program answers.
const RECEIVED: &str = "the receive answered when the bytes came";

/// How long after the program starts [`late_bytes`]'s writer sends.
const ARRIVAL: Duration = Duration::from_millis(250);

/// [`threads_sim_event`]'s program: a receive with a deadline 10 s ahead, on one end of a socket
/// pair whose other end thread `writer` writes after sleeping 250 ms.
fn late_bytes<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t, net) = (Case::new(EVENT, w.clock()), w.threads(), w.net());
    let (near, far) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    let start = w.clock().now();
    let theirs = w.clone();
    let writer = case.setup(
        "threads.spawn",
        t.spawn("writer", move || {
            theirs.clock().sleep_by(start + ARRIVAL);
            theirs.net().send(&far, b"SPX").map_err(|e| e.kind())
        }),
    )?;
    let mut buf = [0_u8; 8];
    let got = net.recv_by(&near, &mut buf, start + SOON);
    let took = w.clock().now().saturating_since(start);
    case.ensure(matches!(got, Ok(Some(3))), "net.recv_by", || {
        format!("answered {got:?} after {took:?}, not the 3 bytes sent at {ARRIVAL:?}")
    })?;
    case.ensure(took >= ARRIVAL && took < ARRIVAL + LATE, "net.recv_by", || {
        format!("answered {took:?} after the program started, where the bytes came at {ARRIVAL:?}")
    })?;
    let sent = joined(&w, &case, writer)?;
    case.ensure(sent == Ok(Some(3)), "net.send", || format!("answered {sent:?} for 3 bytes on a socket pair"))?;
    Ok(RECEIVED.to_owned())
}

/// Checks, through a simulator, that simulated time never passes another part's pending event.
///
/// The program's thread receives with a deadline 10 s ahead on one end of a socket pair; thread
/// `writer` sleeps 250 ms and writes 3 bytes to the other end. The receive must answer the bytes
/// 250 ms after the program started, on the world's clock, and not at its own deadline. For each
/// seed in `0..8` the run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_event<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(EVENT, sim).finishes(SIM_SEEDS, Program::new(late_bytes), "", RECEIVED)
}

const HANDSHAKE: &str = "threads_sim_handshake";

/// The output [`threads_sim_handshake`]'s program answers.
const HANDED: &str = "the parked thread's deadline did not fire";

/// How often each thread of [`hand_over`] hands the turn to the other.
const HANDS: u64 = 100;

/// [`threads_sim_handshake`]'s program: threads `even` and `odd` hand a turn back and forth by
/// spinning, beside thread `parked`, whose park has a deadline 10 s ahead.
fn hand_over<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(HANDSHAKE, w.clock()), w.threads());
    let deadline = case.after(SOON);
    let theirs = w.clone();
    let parked = case.setup("threads.spawn", t.spawn("parked", move || theirs.threads().park_by(deadline).is_some()))?;
    let turn: Arc<AtomicOf<W, u64>> = Arc::new(AtomicWord::new(0));
    let mut spinners = Vec::new();
    for (name, mine) in [("even", 0), ("odd", 1)] {
        let (theirs, turn) = (w.clone(), Arc::clone(&turn));
        spinners.push(case.setup(
            "threads.spawn",
            t.spawn(name, move || {
                for _ in 0..HANDS {
                    while turn.load(SeqCst) % 2 != mine {
                        theirs.threads().spin_hint();
                    }
                    turn.fetch_add(1, SeqCst);
                }
            }),
        )?);
    }
    for h in spinners {
        joined(&w, &case, h)?;
    }
    let early = w.clock().now() < deadline;
    t.unpark(&t.thread_of(&parked));
    let unparked = joined(&w, &case, parked)?;
    case.ensure(early && unparked, "threads.park_by", || {
        format!("after {HANDS} hand-overs by spinning, the parked thread was unparked: {unparked}, before its deadline: {early}")
    })?;
    Ok(HANDED.to_owned())
}

/// Checks, through a simulator, that a parked thread's deadline does not fire while spinning
/// threads can still act.
///
/// Threads `even` and `odd` hand a turn back and forth a hundred times each, each spinning until
/// the turn is its own, beside thread `parked`, whose park has a deadline 10 s ahead. When both
/// have ended the deadline must not have come, and the park must answer the unpark the program
/// then sends. For each seed in `0..8` the run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_handshake<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(HANDSHAKE, sim).finishes(SIM_SEEDS, Program::new(hand_over), "", HANDED)
}

const TAS: &str = "threads_sim_tas_spinner";

/// The output [`threads_sim_tas_spinner`]'s program answers.
const TOOK_THE_LOCK: &str = "the spinner took the lock";

/// [`threads_sim_tas_spinner`]'s program: thread `holder` holds a lock made of one world flag,
/// sleeps 1 ms and releases it, while thread `spinner` swaps the flag until it takes the lock.
fn test_and_set<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(TAS, w.clock()), w.threads());
    let locked = flag::<W>(true);
    let (theirs, lock) = (w.clone(), Arc::clone(&locked));
    let holder = case.setup(
        "threads.spawn",
        t.spawn("holder", move || {
            theirs.clock().sleep_by(theirs.clock().now() + Duration::from_millis(1));
            lock.store(false, SeqCst);
        }),
    )?;
    let theirs = w.clone();
    let spinner = case.setup(
        "threads.spawn",
        t.spawn("spinner", move || {
            while locked.swap(true, SeqCst) {
                theirs.threads().spin_hint();
            }
        }),
    )?;
    joined(&w, &case, holder)?;
    joined(&w, &case, spinner)?;
    Ok(TOOK_THE_LOCK.to_owned())
}

/// Checks, through a simulator, that time moves for a sleeper while another thread spins on a
/// test-and-set lock the sleeper holds.
///
/// Thread `holder` holds a lock made of one world flag, sleeps 1 ms and releases it; thread
/// `spinner` swaps the flag to `true` and hints until the swap answers `false`. The spinner's
/// swaps store what is already there, so the holder's sleep must still end. For each seed in
/// `0..8` the run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_tas_spinner<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(TAS, sim).finishes(SIM_SEEDS, Program::new(test_and_set), "", TOOK_THE_LOCK)
}

const SECOND_LOOK: &str = "threads_sim_second_look";

/// The output [`threads_sim_second_look`]'s program answers.
const FOUND_THE_LOCK: &str = "the poller took the lock before the watchdog's deadline";

/// How far ahead the watchdog's deadline lies in [`handed_lock`].
const WATCHDOG: Duration = Duration::from_secs(1);

/// [`threads_sim_second_look`]'s program: thread `worker` holds a world lock, sleeps 1 ms,
/// releases it and ends; thread `poller` polls for the lock with the plain `lock`, takes it and
/// unparks thread `watchdog`, whose park has a deadline 1 s ahead.
fn handed_lock<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(SECOND_LOOK, w.clock()), w.threads());
    let (lock, held) = (Arc::new(t.mutex(())), flag::<W>(false));
    let deadline = case.after(WATCHDOG);
    let theirs = w.clone();
    let watchdog = case.setup("threads.spawn", t.spawn("watchdog", move || theirs.threads().park_by(deadline).is_some()))?;
    let (theirs, theirs_lock, holding) = (w.clone(), Arc::clone(&lock), Arc::clone(&held));
    let worker = case.setup(
        "threads.spawn",
        t.spawn("worker", move || {
            let (t, clock) = (theirs.threads(), theirs.clock());
            let guard = t.lock_by(&theirs_lock, clock.now() + SOON);
            holding.store(true, SeqCst);
            clock.sleep_by(clock.now() + Duration::from_millis(1));
            guard.is_some()
        }),
    )?;
    let (theirs, wakes) = (w.clone(), t.thread_of(&watchdog));
    let poller = case.setup(
        "threads.spawn",
        t.spawn("poller", move || {
            let t = theirs.threads();
            while !held.load(SeqCst) {
                t.spin_hint();
            }
            while t.lock(&lock).is_none() {
                t.spin_hint();
            }
            t.unpark(&wakes);
        }),
    )?;
    let locked = joined(&w, &case, worker)?;
    case.ensure(locked, "threads.lock_by", || "answered `None` for a lock nobody held".into())?;
    joined(&w, &case, poller)?;
    let in_time = joined(&w, &case, watchdog)?;
    case.ensure(in_time, "threads.park_by", || {
        format!("the watchdog's deadline, {WATCHDOG:?} ahead, came before a poller took the lock its holder had released 1 ms in")
    })?;
    Ok(FOUND_THE_LOCK.to_owned())
}

/// Checks, through a simulator, that time does not move past work handed over in a way no world
/// atomic shows: a lock released to a thread that polls for it.
///
/// Thread `worker` holds a world lock, sleeps 1 ms, releases the lock and ends. Thread `poller`
/// polls with the plain `lock`, hinting after each `None`, and unparks thread `watchdog` once it
/// holds the lock; the watchdog's park has a deadline 1 s ahead. A release changes no world
/// atomic, so when the worker ends the poller looks as idle as before: a simulator that moved
/// time then, without letting the poller pass its loop again, would fire the watchdog first. The
/// park must answer the unpark. For each seed in `0..200` the run must end `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a run that ends otherwise is a breach of
/// `Simulator::run`.
pub fn threads_sim_second_look<S: Simulator>(sim: &S) -> Result<(), Breach> {
    SimCase::new(SECOND_LOOK, sim).finishes(EVERY_SEED, Program::new(handed_lock), "", FOUND_THE_LOCK)
}

const LIVELOCK: &str = "threads_sim_livelock";

/// [`threads_sim_livelock`]'s program. With input `"spin"`, threads `spin-a` and `spin-b` each
/// spin on a flag nobody sets. With input `"load"`, thread `loader` loads such a flag in a loop
/// with no hint. The program joins the first with no deadline.
fn livelock<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(LIVELOCK, w.clock()), w.threads());
    let mut stuck = Vec::new();
    if input == "load" {
        let never = flag::<W>(false);
        stuck.push(case.setup("threads.spawn", t.spawn("loader", move || while !never.load(SeqCst) {}))?);
    } else {
        for name in ["spin-a", "spin-b"] {
            let (theirs, never) = (w.clone(), flag::<W>(false));
            stuck.push(case.setup(
                "threads.spawn",
                t.spawn(name, move || {
                    while !never.load(SeqCst) {
                        theirs.threads().spin_hint();
                    }
                }),
            )?);
        }
    }
    let mut first = stuck.swap_remove(0);
    let ended = t.join_by(&mut first, Timestamp::MAX);
    Err(case.breach("threads.join_by", format!("answered {ended:?} for a thread that never ends")))
}

/// Checks, through a simulator, that a run whose threads spin for ever on words nobody stores is
/// reported, naming each thread and the call it is in.
///
/// With input `"spin"`, two threads each load a flag nobody sets and hint, for ever; with input
/// `"load"`, one thread loads such a flag in a loop with no hint. For each seed in `0..2` each
/// run must end `Stopped`, naming the program's threads in start order (`main` in
/// `threads.join_by`, then `spin-a` and `spin-b`, or `loader`), each with the call it is in, and
/// its schedule must replay to the same end.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`, and a replay that ends otherwise one of `Simulator::replay`. A run that does
/// not end within the simulator's bound aborts the process with a report.
pub fn threads_sim_livelock<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(LIVELOCK, sim);
    let program = Program::new(livelock);
    for seed in 0..2 {
        for (input, names) in [("spin", &["main", "spin-a", "spin-b"][..]), ("load", &["main", "loader"])] {
            let end = case.run(seed, program, input)?;
            match &end {
                RunEnd::Stopped { threads, .. }
                    if threads.iter().map(|t| t.name.as_str()).eq(names.iter().copied()) && threads[0].call == "threads.join_by" && threads.iter().all(|t| !t.call.is_empty()) => {}
                other => return Err(case.wrong_end(seed, input, other, &format!("Stopped, naming {names:?} and the call each is in"))),
            }
            case.replays(&end, program, input)?;
        }
    }
    Ok(())
}

const FORK_REFUSED: &str = "threads_sim_fork_refused";

/// [`threads_sim_fork_refused`]'s program: thread `forker` starts a child process with std,
/// around the world.
fn fork_around<W: World>(w: W, _input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(FORK_REFUSED, w.clock()), w.threads());
    let forker = case.setup("threads.spawn", t.spawn("forker", || Command::new("true").status().is_ok()))?;
    let started = joined(&w, &case, forker)?;
    Ok(format!("a child was started around the world: {started}"))
}

/// Checks, through a simulator, that a fork made around the world ends the run, naming the call.
///
/// A world thread named `forker` starts a child process with `std::process::Command`, which
/// forks. A world whose threads a simulator schedules refuses fork, so for each seed in `0..8`
/// the run must end `Stopped` with `forker` in a `trap.` call.
///
/// The program assumes each run has a process of its own with the trap armed: under a simulator
/// with no trap it runs the program `true` once.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`.
pub fn threads_sim_fork_refused<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(FORK_REFUSED, sim);
    for seed in 0..SIM_SEEDS {
        match case.run(seed, Program::new(fork_around), "")? {
            RunEnd::Stopped { threads, .. } if threads.iter().any(|t| t.name == "forker" && t.call.starts_with("trap.")) => {}
            other => return Err(case.wrong_end(seed, "", &other, "Stopped with `forker` in a `trap.` call")),
        }
    }
    Ok(())
}
