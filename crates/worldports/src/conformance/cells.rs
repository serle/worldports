//! The cells' cases: `World::cached` answers `None` only while another thread runs `init`, a
//! look from inside its own `init` panics, `install` always answers, a panicking `init` hands
//! over to a waiter, a look from a thread-local destructor answers, a fork keeps the forking
//! thread's claim its own, the scope of a world's values, and a waiter through a simulator.

use core::{
    any::{self, Any},
    ptr,
    time::Duration,
};
use std::{
    boxed::Box,
    format,
    io::{self, Write as _},
    panic::{AssertUnwindSafe, catch_unwind, panic_any},
    process,
    string::String,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    vec::Vec,
};

use super::{
    Breach, Forker, RunEnd, Simulator,
    case::{AT_ONCE, Case, SOON, WAIT},
    child::in_child,
    threads::ON_EXIT,
};
use crate::{Clock, JoinHandleOf, MutexOf, Threads, Timestamp, World, WorldCell, shares_process_values};

/// Returns a cell no other run has used: a case's cells are its own.
fn fresh<T>() -> &'static WorldCell<T> {
    Box::leak(Box::new(WorldCell::new()))
}

/// A world thread inside a cell's `init`, until released.
struct InInit<W: World, T: Send + Sync + 'static> {
    handle: JoinHandleOf<W, Option<&'static T>>,
    release: Arc<AtomicBool>,
}

impl<W: World, T: Send + Sync + 'static> InInit<W, T> {
    /// Starts a world thread whose look at `cell` runs `init` until released, and returns once
    /// it is inside `init`.
    fn start(w: &W, case: &Case<W::Clock>, cell: &'static WorldCell<T>, init: impl FnOnce() -> T + Send + 'static) -> Result<Self, Breach> {
        let (theirs, started, release) = (w.clone(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (seen, held) = (Arc::clone(&started), Arc::clone(&release));
        let handle = case.setup(
            "threads.spawn",
            w.threads().spawn("case-in-init", move || {
                theirs.cached(cell, || {
                    seen.store(true, SeqCst);
                    let end = theirs.clock().now() + SOON;
                    while !held.load(SeqCst) && theirs.clock().now() < end {
                        theirs.threads().park_by(end.min(theirs.clock().now() + Duration::from_millis(5)));
                    }
                    init()
                })
            }),
        )?;
        let by = case.after(SOON);
        while !started.load(SeqCst) {
            case.ensure(w.clock().now() < by, "World::cached", || "never ran `init` on an empty cell".into())?;
            w.threads().park_by(w.clock().now() + Duration::from_millis(1));
        }
        Ok(Self { handle, release })
    }

    /// Lets `init` finish and joins the thread: what its look answered.
    fn finish(mut self, w: &W, case: &Case<W::Clock>) -> Result<Option<&'static T>, Breach> {
        self.release.store(true, SeqCst);
        let t = w.threads();
        t.unpark(&t.thread_of(&self.handle));
        match t.join_by(&mut self.handle, case.after(SOON)) {
            Ok(Some(Ok(answer))) => Ok(answer),
            other => Err(case.breach("threads.join_by", format!("answered {:?} for the thread in `init`", other.map(|j| j.map(|r| r.is_ok()))))),
        }
    }
}

/// The message a panic carried, when it is text.
fn message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).into()))
        .unwrap_or_default()
}

/// Counts the values of its kind dropped.
struct Counted(u32, Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.1.fetch_add(1, SeqCst);
    }
}

/// Checks that a look while another thread runs `init` answers `None` at once, and that eight
/// threads each asking for 4,000 cells of their own never see `None`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_look<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("threads_cached_look", w.clock());
    let cell = fresh::<u32>();
    let running = InInit::start(w, &case, cell, || 7)?;
    let looked = case.at_once("World::cached", || w.cached(cell, || 8).copied())?;
    case.ensure(looked.is_none(), "World::cached", || format!("answered {looked:?} while another thread runs `init`, not `None`"))?;
    let theirs = running.finish(w, &case)?.copied();
    case.ensure(theirs == Some(7), "World::cached", || format!("answered {theirs:?} to the thread that ran `init`"))?;
    let again = w.cached(cell, || 9).copied();
    case.ensure(again == Some(7), "World::cached", || format!("answered {again:?} once the value was made, not 7"))?;
    let mut handles = Vec::new();
    for _ in 0..8 {
        let theirs = w.clone();
        let h = case.setup(
            "threads.spawn",
            w.threads()
                .spawn("case-own-cells", move || (0..4_000_u32).filter(|&i| theirs.cached(fresh(), || i) != Some(&i)).count()),
        )?;
        handles.push(h);
    }
    for mut h in handles {
        let missed = w.threads().join_by(&mut h, case.after(SOON));
        case.ensure(matches!(missed, Ok(Some(Ok(0)))), "World::cached", || {
            format!("answered other than the value on a thread's own cells: {missed:?} misses")
        })?;
    }
    Ok(())
}

/// Checks that a look from inside the cell's own `init` panics at once, naming the type.
///
/// Both `cached` and `cached_by` are checked, and after each panic the next look runs `init`. An
/// `install` there answers the installed value, dropping the outer `init`'s.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_reentrant<W: World>(w: &W) -> Result<(), Breach> {
    /// The cell's type, which the panic names.
    struct OrderBook(u32);
    let case = Case::new("threads_cached_reentrant", w.clock());
    for call in ["World::cached", "World::cached_by"] {
        let cell = fresh::<OrderBook>();
        let start = w.clock().now();
        let answer = catch_unwind(AssertUnwindSafe(|| {
            w.cached(cell, || {
                let nested = match call {
                    "World::cached" => w.cached(cell, || OrderBook(1)),
                    _ => w.cached_by(cell, w.clock().now() + SOON, || OrderBook(1)),
                };
                OrderBook(nested.map_or(2, |b| b.0))
            })
            .map(|b| b.0)
        }));
        let took = w.clock().now().saturating_since(start);
        let said = answer.as_ref().err().map(|p| message(p.as_ref()));
        case.ensure(said.as_ref().is_some_and(|m| m.contains("re-entrant") && m.contains("OrderBook")), call, || {
            format!("from inside the cell's own `init` answered {:?} (panic {said:?}), not a panic naming `OrderBook`", answer.as_ref().ok())
        })?;
        case.ensure(took < AT_ONCE, call, || format!("panicked after {took:?}: it waited on its own mark"))?;
        let next = w.cached(cell, || OrderBook(3)).map(|b| b.0);
        case.ensure(next.is_some(), call, || "answered `None` after the panic, where the next look runs `init`".into())?;
    }
    let dropped = Arc::new(AtomicUsize::new(0));
    let inner = fresh::<Counted>();
    let answer = w
        .cached(inner, || {
            let _ = w.install(inner, Counted(4, Arc::clone(&dropped)));
            Counted(5, Arc::clone(&dropped))
        })
        .map(|c| c.0);
    case.ensure(answer == Some(4) && dropped.load(SeqCst) == 1, "World::install", || {
        format!(
            "inside the cell's own `init`: the outer look answered {answer:?} with {} values dropped, not the installed 4 with the outer one dropped",
            dropped.load(SeqCst)
        )
    })
}

/// Checks that an install while another thread runs `init` answers at once with the installed
/// value, and that the initialiser drops its own value and answers the installed one.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_install<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("threads_cached_install", w.clock());
    let cell = fresh::<Counted>();
    let dropped = Arc::new(AtomicUsize::new(0));
    let theirs = Arc::clone(&dropped);
    let running = InInit::start(w, &case, cell, move || Counted(1, theirs))?;
    let installed = case.at_once("World::install", || w.install(cell, Counted(2, Arc::clone(&dropped))))?;
    case.ensure(installed.0 == 2, "World::install", || format!("answered {} beside an `init`, not the installed 2", installed.0))?;
    let initialiser = running.finish(w, &case)?;
    case.ensure(initialiser.is_some_and(|v| ptr::eq(v, installed)) && dropped.load(SeqCst) == 1, "World::cached", || {
        format!(
            "the initialiser answered {:?} with {} values dropped, not the installed value with its own dropped",
            initialiser.map(|c| c.0),
            dropped.load(SeqCst)
        )
    })
}

/// Checks that an `init` that panics, caught by its caller, wakes a `cached_by` waiter, which runs
/// `init` itself and answers.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_panic<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("threads_cached_panic", w.clock());
    let cell = fresh::<u32>();
    let caught = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&caught);
    let (theirs, release, started) = (w.clone(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (held, seen) = (Arc::clone(&release), Arc::clone(&started));
    let mut panicking = case.setup(
        "threads.spawn",
        w.threads().spawn("case-panics", move || {
            let r = catch_unwind(AssertUnwindSafe(|| {
                theirs.cached(cell, || -> u32 {
                    seen.store(true, SeqCst);
                    let end = theirs.clock().now() + SOON;
                    while !held.load(SeqCst) && theirs.clock().now() < end {
                        theirs.threads().park_by(end.min(theirs.clock().now() + Duration::from_millis(5)));
                    }
                    panic_any("no SPX quote")
                })
            }));
            saw.store(r.is_err(), SeqCst);
        }),
    )?;
    let by = case.after(SOON);
    while !started.load(SeqCst) && w.clock().now() < by {
        w.threads().park_by(w.clock().now() + Duration::from_millis(1));
    }
    let waiter_world = w.clone();
    let mut waiter = case.setup(
        "threads.spawn",
        w.threads().spawn("case-waiter", move || waiter_world.cached_by(cell, waiter_world.clock().now() + SOON, || 2).copied()),
    )?;
    w.clock().sleep_by(case.after(WAIT));
    release.store(true, SeqCst);
    w.threads().unpark(&w.threads().thread_of(&panicking));
    let _ = w.threads().join_by(&mut panicking, case.after(SOON));
    case.ensure(caught.load(SeqCst), "World::cached", || "the panicking `init` did not reach its caller".into())?;
    let woke = w.threads().join_by(&mut waiter, case.after(SOON));
    case.ensure(matches!(woke, Ok(Some(Ok(Some(2))))), "World::cached_by", || {
        format!("the waiter answered {woke:?} after the `init` it waited on panicked, not its own value")
    })?;
    let next = w.cached(cell, || 3).copied();
    case.ensure(next == Some(2), "World::cached", || format!("answered {next:?} after the takeover, not 2"))
}

/// Checks that a `cached` from a thread-local destructor registered before the thread's first
/// `cached` answers, and that no cell is left marked running when the thread ends.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_tls_destructor<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("threads_cached_tls_destructor", w.clock());
    let cell = fresh::<u32>();
    let seen = Arc::new(AtomicU32::new(0));
    let (theirs, record) = (w.clone(), Arc::clone(&seen));
    let mut h = case.setup(
        "threads.spawn",
        w.threads().spawn("case-tls-cached", move || {
            let late = theirs.clone();
            ON_EXIT.with(|e| *e.0.borrow_mut() = Some(Box::new(move || record.store(late.cached(cell, || 9).copied().unwrap_or(1), SeqCst))));
            let _ = theirs.cached(fresh::<u8>(), || 1);
        }),
    )?;
    let joined = w.threads().join_by(&mut h, case.after(SOON)).map(|j| j.map(|r| r.is_ok()));
    case.ensure(matches!(joined, Ok(Some(true))), "threads.join_by", || format!("answered {joined:?} for the thread"))?;
    let got = seen.load(SeqCst);
    case.ensure(got == 9, "World::cached", || format!("from a thread-local destructor answered {got}, not 9 (1 is `None`)"))?;
    let after = w.cached(cell, || 10).copied();
    case.ensure(after == Some(9), "World::cached", || format!("answered {after:?} once the thread ended: its cell was left marked"))
}

/// Checks the cells across a real fork.
///
/// A child forked while another thread is in `init` runs `init` itself; a child forked by the
/// thread in `init` keeps the cell its own, so a thread the child starts answers `None`; and a
/// value installed before the fork stays done.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`], or the forked child's end.
pub fn threads_cached_fork<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let case = Case::new("threads_cached_fork", w.clock());
    let other = fresh::<u32>();
    let running = InInit::start(w, &case, other, || 1)?;
    let checked = in_child(case.name, forker, || {
        let got = w.cached(other, || 2).copied();
        case.ensure(got == Some(2), "World::cached", || {
            format!("in a child forked while another thread ran `init` answered {got:?}, not its own 2")
        })
    });
    let theirs = running.finish(w, &case)?.copied();
    checked?;
    case.ensure(theirs == Some(1), "World::cached", || format!("answered {theirs:?} in the parent after the fork, not 1"))?;

    let own = fresh::<u32>();
    let mut forked = Ok(());
    let parent = w.cached(own, || {
        forked = in_child(case.name, forker, || {
            let theirs = w.clone();
            let mut h = case.setup("threads.spawn", w.threads().spawn("case-child-look", move || theirs.cached(own, || 3).copied()))?;
            let looked = w.threads().join_by(&mut h, case.after(SOON)).map(|j| j.map(Result::ok));
            case.ensure(matches!(looked, Ok(Some(Some(None)))), "World::cached", || {
                format!("a thread of a child forked inside `init` answered {looked:?}, not `None`: the forking thread's claim is the child's")
            })
        });
        4
    });
    forked?;
    case.ensure(parent == Some(&4), "World::cached", || format!("answered {parent:?} in the parent of a fork inside `init`"))?;

    let done = fresh::<u32>();
    let _ = w.install(done, 5);
    in_child(case.name, forker, || {
        let got = w.cached(done, || 6).copied();
        case.ensure(got == Some(5), "World::cached", || format!("in a child answered {got:?} for a value installed before the fork, not 5"))
    })
}

/// Checks the scope of two worlds' values.
///
/// When both share the process's cells ([`shares_process_values`]), a cell has one value for
/// both; otherwise each keeps its own. Either way a world answers its own value again.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_per_world<W: World, V: World>(w: &W, other: &V) -> Result<(), Breach> {
    let case = Case::new("threads_cached_per_world", w.clock());
    let cell = fresh::<u32>();
    let deadline = case.after(SOON);
    let (mine, theirs) = (w.cached_by(cell, deadline, || 1), other.cached_by(cell, other.clock().now() + SOON, || 2));
    let shared = shares_process_values(w) && shares_process_values(other);
    let held = match (mine, theirs) {
        (Some(a), Some(b)) if shared => ptr::eq(a, b) && *a == 1,
        (Some(a), Some(b)) => *a == 1 && *b == 2,
        _ => false,
    };
    case.ensure(held, "World::cached_by", || {
        format!(
            "answered {mine:?} and {theirs:?} for one cell, the worlds {} the process's values",
            if shared { "sharing" } else { "not both sharing" }
        )
    })?;
    let again = w.cached_by(cell, deadline, || 3);
    case.ensure(again.is_some_and(|a| mine.is_some_and(|m| ptr::eq(a, m))), "World::cached_by", || {
        format!("answered {again:?} the second time, not {mine:?}")
    })
}

/// A library's per-world singleton, generic over the world: a gate holding a lock of the world's.
struct Gate<M>(M);

/// The per-world singleton idiom: one type-erased cell, keyed by the types the value stores.
fn gate<W: World>(w: &W, deadline: Timestamp) -> Result<&'static Gate<MutexOf<W, u32>>, String> {
    static GATE: WorldCell<Box<dyn Any + Send + Sync>> = WorldCell::new();
    let stored = w.cached_by(&GATE, deadline, || Box::new(Gate(w.threads().mutex(0_u32)))).ok_or("the gate is still being built")?;
    stored
        .downcast_ref::<Gate<MutexOf<W, u32>>>()
        .ok_or_else(|| format!("the gate holds another world's lock, not `{}`", any::type_name::<MutexOf<W, u32>>()))
}

/// Checks the per-world singleton idiom keyed by `MutexOf<W, _>`: two worlds that share the
/// process's cells and whose locks are one type (`Host` and `Host<TokioClock>`) get one value.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn threads_cached_stored_key<W: World, V: World>(w: &W, other: &V) -> Result<(), Breach> {
    let case = Case::new("threads_cached_stored_key", w.clock());
    let (mine, theirs) = (gate(w, case.after(SOON)), gate(other, other.clock().now() + SOON));
    match (mine, theirs) {
        (Ok(a), Ok(b)) => case.ensure(ptr::addr_eq(a, b), "World::cached_by", || {
            "two worlds sharing the process's cells, their locks one type, kept two gates".into()
        }),
        (a, b) => Err(case.breach("World::cached_by", format!("the gate answered {:?} and {:?}", a.err(), b.err()))),
    }
}

/// The seeds [`threads_sim_cached_wait`] runs.
const SIM_SEEDS: u64 = 8;

/// Checks, through a simulator, that a `cached_by` waits through the world while another thread
/// runs `init`.
///
/// The `init` makes world calls. Two threads asking for one cell both get the value, and while
/// `init` has not ended, a second asker answers `None` at its deadline. Each seed in `0..8` must
/// end its run `Finished`. A run that has not returned [`Simulator::report_within`] plus 5 s
/// after it began aborts the process with a report on standard error: a hung run cannot be
/// stopped from outside, and a suite that hangs reports nothing.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; a run that did not finish is a breach of
/// `Simulator::run`, and a [`Simulator::simulated_time_within`] no longer than the case's waits a
/// breach of that bound.
pub fn threads_sim_cached_wait<S: Simulator>(sim: &S) -> Result<(), Breach> {
    const NAME: &str = "threads_sim_cached_wait";
    let longest = WAIT + SOON + SOON;
    let bound = sim.simulated_time_within();
    if bound <= longest {
        return Err(Breach::Answer {
            case: NAME,
            call: "Simulator::simulated_time_within",
            what: format!("answered {bound:?}: a wait of the case's, up to {longest:?}, would count as never ending"),
        });
    }
    for seed in 0..SIM_SEEDS {
        let answer: Arc<Mutex<Option<Result<(), Breach>>>> = Arc::new(Mutex::new(None));
        let given = Arc::clone(&answer);
        let end = within(sim.report_within() + REPORT_MARGIN, format!("{NAME}: seed {seed}"), || {
            sim.run(seed, move |w| {
                let checked = cached_wait(&w);
                *given.lock().unwrap_or_else(PoisonError::into_inner) = Some(checked);
            })
        });
        let run = |what: String| Breach::Answer {
            case: NAME,
            call: "Simulator::run",
            what: format!("seed {seed} {what}"),
        };
        if end != RunEnd::Finished {
            return Err(run(format!("ended {end:?}, not Finished")));
        }
        answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| Err(run("finished without running the program".into())))?;
    }
    Ok(())
}

/// How long past a simulator's stated [`Simulator::report_within`] a run may go before a case
/// calls it hung.
const REPORT_MARGIN: Duration = Duration::from_secs(5);

/// Runs `run` and answers what it returns, aborting the process with a report naming `what` if
/// it has not returned `bound` after it began.
fn within<T>(bound: Duration, what: String, run: impl FnOnce() -> T) -> T {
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

/// [`threads_sim_cached_wait`]'s program, in the run's world.
fn cached_wait<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("threads_sim_cached_wait", w.clock());
    let cell = fresh::<u32>();
    let running = InInit::start(w, &case, cell, || 7)?;
    let theirs = w.clone();
    let mut waiter = case.setup(
        "threads.spawn",
        w.threads().spawn("case-waiter", move || theirs.cached_by(cell, theirs.clock().now() + SOON, || 8).copied()),
    )?;
    w.clock().sleep_by(case.after(WAIT));
    let first = running.finish(w, &case)?.copied();
    let second = w.threads().join_by(&mut waiter, case.after(SOON));
    case.ensure(first == Some(7) && matches!(second, Ok(Some(Ok(Some(7))))), "World::cached_by", || {
        format!("the thread in `init` answered {first:?} and the one waiting on it {second:?}, not 7 to both")
    })?;

    let cell = fresh::<u32>();
    let running = InInit::start(w, &case, cell, || 9)?;
    case.nothing_by("World::cached_by", |by| w.cached_by(cell, by, || 10).copied())?;
    let first = running.finish(w, &case)?.copied();
    case.ensure(first == Some(9), "World::cached", || format!("the thread in `init` answered {first:?} after a waiter gave up, not 9"))
}
