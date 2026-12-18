//! Library calls: the seam a world offers these cases ([`ObservedRun`]), and the cases.

use core::{cell::Cell, mem, num::NonZeroI32, panic::Location, time::Duration};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{Breach, Program, RunEnd};
use crate::{ByCode, Call, CannotFail, Clock, Code, Convention, EventfdFlags, LibraryCall, MinusOneErrno, Os, Point, Site, Threads, Verdict, World, WorldExt, errno, set_errno};

/// What an observer answers: to the `nth` call of `entry`, counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The call's catalogue entry.
    pub entry: &'static str,
    /// Which of its calls, from 1.
    pub nth: u32,
    /// What the observer does there.
    pub reply: Reply,
}

/// What an observer does when it is told of a call about to be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// It answers this.
    Verdict(Verdict),
    /// It panics.
    Panic,
}

/// One thing a world was told. Plain data, so a simulator may run the program in another process.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Step {
    /// A labelled call is about to be made.
    EnteredSite {
        /// The site.
        site: String,
        /// The entry it labels.
        entry: String,
    },
    /// The labelled call ended.
    LeftSite,
    /// The program reached a point.
    Reached {
        /// The point.
        point: String,
    },
    /// A call is about to be made, with what the hook was told of it.
    Entered {
        /// The entry.
        entry: String,
        /// `TypedCall::handle`.
        handle: Option<u64>,
        /// `TypedCall::refusable`.
        refusable: bool,
        /// `TypedCall::may_wait`.
        may_wait: bool,
        /// `TypedCall::moves_ownership`.
        moves_ownership: bool,
        /// The caller's line.
        line: u32,
    },
    /// A call returned, with its failure code if it failed.
    Left {
        /// The entry.
        entry: String,
        /// The code.
        failure: Option<i32>,
    },
    /// A call panicked.
    Unwound {
        /// The entry.
        entry: String,
    },
    /// A call was not made: its verdict was rejected.
    NotMade {
        /// The entry.
        entry: String,
    },
}

/// A world the library-call cases can look into: it runs a program with an observer that gives
/// these answers, and says what its hooks were told.
pub trait ObservedRun {
    /// The world a run's program is given: one per run.
    type World: World;

    /// Runs `program` with these answers, and returns how it ended and the steps the world was
    /// told, in order.
    fn run(&self, answers: &[Answer], program: Program<Self::World>, input: &str) -> (RunEnd, Vec<Step>);
}

const ENOMEM: NonZeroI32 = NonZeroI32::new(12).unwrap();
const CODES: &[Code] = &[("ENOMEM", ENOMEM)];

macro_rules! entry {
    ($name:ident, $entry:literal, $returned:ty, $fails:ty, $codes:expr, $waits:literal, $moves:literal) => {
        enum $name {}
        impl Call for $name {
            const ENTRY: &'static str = $entry;
        }
        impl LibraryCall for $name {
            type Handle = u64;
            type Returned = $returned;
            type Fails = $fails;
            const CODES: &'static [Code] = $codes;
            const MAY_WAIT: bool = $waits;
            const MOVES_OWNERSHIP: bool = $moves;
        }
    };
}
entry!(Post, "suite.post", i32, ByCode, CODES, false, false);
entry!(Take, "suite.take", i32, MinusOneErrno, CODES, true, true);
entry!(Flush, "suite.flush", (), CannotFail, &[], false, false);

/// An entry whose convention makes a world call to find the code.
enum Ask {}
impl Call for Ask {
    const ENTRY: &'static str = "suite.ask";
}
impl LibraryCall for Ask {
    type Handle = ();
    type Returned = i32;
    type Fails = Asks;
    const CODES: &'static [Code] = CODES;
    const MAY_WAIT: bool = false;
    const MOVES_OWNERSHIP: bool = false;
}
/// Makes a world call of its own.
struct Asks(Box<dyn Fn()>);
impl Asks {
    fn of<W: World>(w: &W) -> Self {
        let w = w.clone();
        Self(Box::new(move || {
            let _ = w.os().getpid();
        }))
    }
}
impl Convention<i32> for Asks {
    fn fail(&self, code: NonZeroI32) -> i32 {
        (self.0)();
        code.get()
    }
    fn code(&self, answer: &i32) -> Option<NonZeroI32> {
        (self.0)();
        NonZeroI32::new(*answer)
    }
}

// The suite's own calls are the program's own code: a simulator need not treat them as a library's.
#[cfg_attr(feature = "site_tables", expect(unsafe_code, reason = "linkme places this crate's own table with a link section"))]
#[expect(clippy::allow_attributes, reason = "the macro allows what a table in another crate may leave unused")]
mod rows {
    use super::{Ask, Flush, Post, Take};
    crate::library_calls! { none: [Post, Take, Flush, Ask] }
}

const POST: Site<Post> = Site::__new("suite.labelled");
const TAKE: Site<Take> = Site::__new("suite.taken");
const POINT: Site<Point> = Site::__new("suite.point");

/// Writes `errno` when dropped, as safe code that closes a file may.
struct Scribbles;
impl Drop for Scribbles {
    fn drop(&mut self) {
        set_errno(99);
    }
}

type Outcome = Result<String, Breach>;

fn breach(case: &'static str, call: &'static str, what: String) -> Breach {
    Breach::Answer { case, call, what }
}

/// Runs `program`, and checks what it answered and the steps of the suite's own entries.
fn check<R: ObservedRun>(world: &R, case: &'static str, answers: &[Answer], program: fn(R::World, &str) -> Outcome, answered: &str, told: &[&str]) -> Result<Vec<Step>, Breach> {
    let (end, steps) = world.run(answers, Program::new(program), "");
    let output = match end {
        RunEnd::Finished { output, .. } => output,
        other => return Err(breach(case, "WorldExt::call", format!("ended the run: {other:?}"))),
    };
    if output != answered {
        return Err(breach(case, "PreparedCall::run", format!("answered {output:?}, not {answered:?}")));
    }
    let mut ours = vec![];
    let mut got = vec![];
    for step in steps {
        let text = match &step {
            Step::EnteredSite { site, entry } => format!("site {site} {entry}"),
            Step::LeftSite => "left site".to_owned(),
            Step::Reached { point } => format!("point {point}"),
            Step::Entered { entry, .. } => format!("enter {entry}"),
            Step::Left { entry, failure: None } => format!("leave {entry}"),
            Step::Left { entry, failure: Some(code) } => format!("leave {entry} failed {code}"),
            Step::Unwound { entry } => format!("unwound {entry}"),
            Step::NotMade { entry } => format!("not made {entry}"),
        };
        if text.contains("suite.") || text == "left site" || told.contains(&text.as_str()) {
            got.push(text);
            ours.push(step);
        }
    }
    if got != told {
        return Err(breach(case, "World::enter_call", format!("told {got:?}, not {told:?}")));
    }
    Ok(ours)
}

const fn verdict(entry: &'static str, nth: u32, verdict: Verdict) -> Answer {
    Answer {
        entry,
        nth,
        reply: Reply::Verdict(verdict),
    }
}

/// Whether `f` panicked.
fn panics(f: impl FnOnce()) -> bool {
    catch_unwind(AssertUnwindSafe(f)).is_err()
}

/// Checks that a call enters once and leaves once: bare, at a site, and when it panics; and that
/// a point is told.
///
/// # Errors
/// The first rule seen broken.
pub fn library_call_pairs<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let bare = w.call::<Post>(7).run(|| 0);
        let failed = w.at(POST).call(7).run(|| 5);
        w.at(POINT).reach();
        let panicked = panics(|| {
            w.at(POST).call(7).run(|| panic!("the library panics"));
        });
        Ok(format!("{bare} {failed} {panicked}"))
    }
    let told = [
        "enter suite.post",
        "leave suite.post",
        "site suite.labelled suite.post",
        "enter suite.post",
        "leave suite.post failed 5",
        "left site",
        "point suite.point",
        "site suite.labelled suite.post",
        "enter suite.post",
        "unwound suite.post",
        "left site",
    ];
    check(world, "library_call_pairs", &[], program::<R::World>, "0 5 true", &told).map(drop)
}

/// Checks that a refused call is not made, has no leave and gives the failed answer.
///
/// # Errors
/// The first rule seen broken.
pub fn library_refusal<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let made = Cell::new(0);
        let real = || {
            made.set(made.get() + 1);
            0
        };
        Ok(format!("{} {} made {}", w.call::<Post>(7).run(real), w.at(POST).call(7).run(real), made.get()))
    }
    let answers = [verdict(Post::ENTRY, 1, Verdict::Refuse(ENOMEM)), verdict(Post::ENTRY, 2, Verdict::Refuse(ENOMEM))];
    let told = ["enter suite.post", "site suite.labelled suite.post", "enter suite.post", "left site"];
    check(world, "library_refusal", &answers, program::<R::World>, "12 12 made 0", &told).map(drop)
}

/// Checks that `run_always` is not refusable and always runs: also when the observer refuses it,
/// which is reported after the call, and when it panics.
///
/// # Errors
/// The first rule seen broken.
pub fn library_always<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let made = Cell::new(0);
        let real = || {
            made.set(made.get() + 1);
            0
        };
        let refused = panics(|| {
            w.call::<Post>(7).run_always(real);
        });
        let reported = panics(|| {
            w.call::<Post>(7).run_always(real);
        });
        let panicked = panics(|| {
            w.at(POST).call(7).run_always(real);
        });
        Ok(format!("{refused} {reported} {panicked} made {}", made.get()))
    }
    let answers = [
        verdict(Post::ENTRY, 1, Verdict::Refuse(ENOMEM)),
        verdict(Post::ENTRY, 2, Verdict::RunThenReport(ENOMEM)),
        Answer {
            entry: Post::ENTRY,
            nth: 3,
            reply: Reply::Panic,
        },
    ];
    let told = [
        "enter suite.post",
        "leave suite.post",
        "enter suite.post",
        "leave suite.post",
        "site suite.labelled suite.post",
        "enter suite.post",
        "left site",
    ];
    let steps = check(world, "library_always", &answers, program::<R::World>, "true true true made 3", &told)?;
    if steps.iter().any(|s| matches!(s, Step::Entered { refusable: true, .. })) {
        return Err(breach("library_always", "TypedCall::refusable", "was true for `run_always`".to_owned()));
    }
    Ok(())
}

/// Checks the verdicts worldports rejects, and one it allows.
///
/// For a rejected one the program panics and the call is not made, and after a rejected
/// `RunThenReport` the observer is told once that it was not made. An allowed one makes the call,
/// tells the truth and reports the failure.
///
/// # Errors
/// The first rule seen broken.
pub fn library_verdicts<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let made = Cell::new(0);
        let real = || {
            made.set(made.get() + 1);
            0
        };
        let reported = w.call::<Post>(7).run(real);
        let mut rejected = vec![];
        for _ in 0..2 {
            rejected.push(panics(|| {
                w.call::<Post>(7).run(real);
            }));
        }
        rejected.push(panics(|| {
            w.call::<Take>(7).run(real);
        }));
        rejected.push(panics(|| w.call::<Flush>(7).run(|| made.set(made.get() + 1))));
        Ok(format!("{reported} {rejected:?} made {}", made.get()))
    }
    let unlisted = const { NonZeroI32::new(-5).unwrap() };
    let answers = [
        verdict(Post::ENTRY, 1, Verdict::RunThenReport(ENOMEM)),
        verdict(Post::ENTRY, 2, Verdict::Refuse(unlisted)),
        verdict(Post::ENTRY, 3, Verdict::RunThenReport(unlisted)),
        verdict(Take::ENTRY, 1, Verdict::RunThenReport(ENOMEM)),
        verdict(Flush::ENTRY, 1, Verdict::Refuse(ENOMEM)),
    ];
    let told = [
        "enter suite.post",
        "leave suite.post",
        "enter suite.post",
        "enter suite.post",
        "not made suite.post",
        "enter suite.take",
        "not made suite.take",
        "enter suite.flush",
    ];
    check(world, "library_verdicts", &answers, program::<R::World>, "12 [true, true, true, true] made 1", &told).map(drop)
}

/// Checks that the observer is told the handle, the facts and the program's line.
///
/// # Errors
/// The first rule seen broken.
pub fn library_facts<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    /// A library's method.
    #[track_caller]
    fn post<W: World>(w: &W) -> u32 {
        w.call::<Post>(7).run(|| 0);
        Location::caller().line()
    }
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let line = post(&w);
        w.at(TAKE).call(0).run(|| 0);
        w.call::<Flush>(9).run(|| ());
        Ok(line.to_string())
    }
    let (end, steps) = world.run(&[], Program::new(program::<R::World>), "");
    let RunEnd::Finished { output, .. } = end else {
        return Err(breach("library_facts", "WorldExt::call", format!("ended the run: {end:?}")));
    };
    let got: Vec<String> = steps
        .iter()
        .filter_map(|s| match s {
            Step::Entered {
                entry,
                handle,
                refusable,
                may_wait,
                moves_ownership,
                ..
            } if entry.starts_with("suite.") => Some(format!("{entry} {handle:?} {refusable} {may_wait} {moves_ownership}")),
            _ => None,
        })
        .collect();
    let want = ["suite.post Some(7) true false false", "suite.take Some(0) true true true", "suite.flush Some(9) false false false"];
    if got != want {
        return Err(breach("library_facts", "World::enter_call", format!("was told {got:?}, not {want:?}")));
    }
    match steps.iter().find_map(|s| match s {
        Step::Entered { entry, line, .. } if entry == Post::ENTRY => Some(line.to_string()),
        _ => None,
    }) {
        Some(line) if line == output => Ok(()),
        line => Err(breach("library_facts", "World::enter_call", format!("was told line {line:?}, and the program's is {output}"))),
    }
}

/// Checks `errno`: after a call it is what the call left, and after a refusal what the convention
/// wrote, also at a site and when the closure's own drop writes it.
///
/// # Errors
/// The first rule seen broken.
pub fn library_errno<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let mut seen = vec![];
        for at_site in [false, true, false, true] {
            set_errno(1);
            let owned = Scribbles;
            let real = move || {
                mem::forget(owned);
                set_errno(77);
                -1
            };
            let answer = if at_site { w.at(TAKE).call(7).run(real) } else { w.call::<Take>(7).run(real) };
            seen.push((answer, errno()));
        }
        Ok(format!("{seen:?}"))
    }
    let answers = [verdict(Take::ENTRY, 3, Verdict::Refuse(ENOMEM)), verdict(Take::ENTRY, 4, Verdict::Refuse(ENOMEM))];
    let told = [
        "enter suite.take",
        "leave suite.take failed 77",
        "site suite.taken suite.take",
        "enter suite.take",
        "leave suite.take failed 77",
        "left site",
        "enter suite.take",
        "site suite.taken suite.take",
        "enter suite.take",
        "left site",
    ];
    check(world, "library_errno", &answers, program::<R::World>, "[(-1, 77), (-1, 77), (-1, 12), (-1, 12)]", &told).map(drop)
}

/// Checks that calls and sites nest: a library that calls back enters the inner call before
/// leaving the outer.
///
/// # Errors
/// The first rule seen broken.
pub fn library_nests<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let answer = w.at(POST).call(1).run(|| {
            w.at(TAKE).call(2).run(|| 0);
            3
        });
        Ok(answer.to_string())
    }
    let told = [
        "site suite.labelled suite.post",
        "enter suite.post",
        "site suite.taken suite.take",
        "enter suite.take",
        "leave suite.take",
        "left site",
        "leave suite.post failed 3",
        "left site",
    ];
    check(world, "library_nests", &[], program::<R::World>, "3", &told).map(drop)
}

/// Checks that a world call made while a convention is being asked is told to nobody, and the
/// same call made by the program is.
///
/// # Errors
/// The first rule seen broken.
pub fn library_untold<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let failed = w.call::<Ask>(()).convention(Asks::of(&w)).run(|| 5);
        let refused = w.call::<Ask>(()).convention(Asks::of(&w)).run(|| 0);
        let _ = w.os().getpid();
        Ok(format!("{failed} {refused}"))
    }
    let told = ["enter suite.ask", "leave suite.ask failed 5", "enter suite.ask", "enter os.getpid", "leave os.getpid"];
    check(world, "library_untold", &[verdict("suite.ask", 2, Verdict::Refuse(ENOMEM))], program::<R::World>, "5 12", &told).map(drop)
}

/// Checks the clock's calls: each is told once, with the program's line; a part's own reads of the
/// clock are told to nobody; and an async sleep enters when it is made, leaves when it is dropped,
/// and pairs the two by a number of its own.
///
/// # Errors
/// The first rule seen broken.
pub fn clock_told<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    const CASE: &str = "clock_told";
    fn program<W: World>(w: W, _: &str) -> Outcome {
        let fail = |call, source| Breach::Setup { case: CASE, call, source };
        let (now, line) = (w.clock().now(), line!());
        let event = w.os().eventfd(0, EventfdFlags::empty()).map_err(|e| fail("os.eventfd", e))?;
        let _ = w.os().eventfd_read_by(&event, now + Duration::from_millis(2));
        let mutex = w.threads().mutex(0);
        let held = w.threads().lock(&mutex);
        let _ = w.threads().lock_by(&mutex, now + Duration::from_millis(4));
        drop(held);
        let first = w.clock().sleep_by_async(now + Duration::from_secs(9));
        let second = w.clock().sleep_by_async(now);
        drop(first);
        drop(second);
        Ok(line.to_string())
    }
    let (end, steps) = world.run(&[], Program::new(program::<R::World>), "");
    let RunEnd::Finished { output, .. } = end else {
        return Err(breach(CASE, "World::clock", format!("ended the run: {end:?}")));
    };
    let mut pairs = vec![];
    let got: Vec<String> = steps
        .iter()
        .filter_map(|s| match s {
            Step::Entered { entry, line, .. } if entry == "clock.now" => Some(format!("enter {entry} at {line}")),
            Step::Entered { entry, handle, .. } if entry.starts_with("clock.") => {
                pairs.push(*handle);
                Some(format!("enter {entry}"))
            }
            Step::Left { entry, .. } if entry.starts_with("clock.") => Some(format!("leave {entry}")),
            _ => None,
        })
        .collect();
    let now = format!("enter clock.now at {output}");
    let want = [
        now.as_str(),
        "leave clock.now",
        "enter clock.sleep_by_async",
        "enter clock.sleep_by_async",
        "leave clock.sleep_by_async",
        "leave clock.sleep_by_async",
    ];
    if got != want {
        return Err(breach(CASE, "World::clock", format!("was told {got:?}, not {want:?}")));
    }
    match pairs[..] {
        [Some(a), Some(b)] if a != b => Ok(()),
        _ => Err(breach(CASE, "Clock::sleep_by_async", format!("two sleeps were told the numbers {pairs:?}"))),
    }
}

/// Runs every library-call case, and the clock's.
///
/// # Errors
/// The first rule seen broken.
pub fn library_calls<R: ObservedRun>(world: &R) -> Result<(), Breach> {
    library_call_pairs(world)?;
    library_refusal(world)?;
    library_always(world)?;
    library_verdicts(world)?;
    library_facts(world)?;
    library_errno(world)?;
    library_nests(world)?;
    library_untold(world)?;
    clock_told(world)
}

/// Checks a library's entry `C` against its convention: `code(fail(c))` is `c` for every listed
/// code, unless the convention says its failed answer is also a true one.
///
/// # Errors
/// The first code that does not read back.
pub fn library_codes<C: LibraryCall>(convention: &C::Fails) -> Result<(), Breach> {
    if !<C::Fails as Convention<C::Returned>>::READS_BACK {
        return Ok(());
    }
    for (name, code) in C::CODES {
        let back = convention.code(&convention.fail(*code));
        if back != Some(*code) {
            return Err(breach("library_codes", C::ENTRY, format!("fails with {name} ({code}), and its convention reads {back:?}")));
        }
    }
    Ok(())
}
