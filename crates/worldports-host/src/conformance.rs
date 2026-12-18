//! The library-call cases on worldports' own worlds, and the check of a kernel that wraps another.

use core::{any::Any, num::NonZeroI32, panic::Location, time::Duration};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
};

use worldports::{
    ByCode, Call, Code, EventfdFlags, LibraryCall, MinusOneErrno, Os, PerWorld, Point, Site, Timestamp, Verdict, World, WorldExt,
    conformance::{Answer, Breach, ObservedRun, Program, Reply, RunEnd, Schedule, Step, panic_text},
    errno, set_errno,
};

use crate::{
    DlLoader, Ended, Host, Kernel, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, LibcThreads, Observed, Observer, Parts, PosixShm, StdEnv, StdFs, SystemClock, ToldClock, TypedCall,
    observed, parts,
};

/// What `observed! { observer: o }` makes, as a type.
pub type ObservedParts<O> = Parts<
    ToldClock<SystemClock, Observed<O>>,
    StdFs<Observed<O>>,
    StdEnv<Observed<O>>,
    LibcOs<SystemClock, Observed<O>>,
    LibcNet<SystemClock, Observed<O>>,
    LibcProcesses<SystemClock, Observed<O>, StdEnv>,
    LibcSignals<SystemClock, Observed<O>>,
    PosixShm<Observed<O>>,
    DlLoader<Observed<O>>,
    LibcRandom<Observed<O>>,
    LibcThreads<SystemClock, Observed<O>>,
    Observed<O>,
    PerWorld,
>;

/// An observer that writes down each step and gives the answers it was made with.
#[derive(Clone, Debug)]
pub struct Recorder {
    answers: Arc<[Answer]>,
    steps: Arc<Mutex<Vec<Step>>>,
}

impl Recorder {
    /// Returns a recorder that gives `answers`.
    #[must_use]
    pub fn new(answers: &[Answer]) -> Self {
        Self {
            answers: answers.into(),
            steps: Arc::default(),
        }
    }
    /// Returns the steps so far.
    #[must_use]
    pub fn steps(&self) -> Vec<Step> {
        self.steps.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    fn push(&self, step: Step) -> Vec<Step> {
        let mut steps = self.steps.lock().unwrap_or_else(PoisonError::into_inner);
        steps.push(step);
        steps.clone()
    }
}

impl Observer for Recorder {
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        let steps = self.push(Step::Entered {
            entry: call.entry().to_owned(),
            handle: call.handle(),
            refusable: call.refusable(),
            may_wait: call.may_wait(),
            moves_ownership: call.moves_ownership(),
            line: Location::caller().line(),
        });
        let nth = steps.iter().filter(|s| matches!(s, Step::Entered { entry, .. } if entry == call.entry())).count();
        match self.answers.iter().find(|a| a.entry == call.entry() && a.nth as usize == nth).map(|a| a.reply) {
            None => Verdict::Run,
            Some(Reply::Verdict(verdict)) => verdict,
            Some(Reply::Panic) => panic!("the observer panics at call {nth} of `{}`", call.entry()),
        }
    }
    fn leave(&self, call: &TypedCall<'_>, end: Ended) {
        let entry = call.entry().to_owned();
        self.push(match end {
            Ended::Ok => Step::Left { entry, failure: None },
            Ended::Failed(code) => Step::Left { entry, failure: Some(code.get()) },
            Ended::Panicked => Step::Unwound { entry },
            Ended::NotMade => Step::NotMade { entry },
        });
        set_errno(98); // the kernel under an observer puts it back
    }
    fn enter_site(&self, site: &'static str, entry: &'static str) {
        self.push(Step::EnteredSite {
            site: site.to_owned(),
            entry: entry.to_owned(),
        });
    }
    fn leave_site(&self) {
        self.push(Step::LeftSite);
        set_errno(97);
    }
    fn reach_point(&self, point: &'static str, _: Option<&mut dyn Any>) {
        self.push(Step::Reached { point: point.to_owned() });
    }
}

fn run<W: World>(w: W, program: Program<W>, input: &str) -> RunEnd {
    let (seed, schedule) = (0, Schedule::new(vec![]));
    match catch_unwind(AssertUnwindSafe(|| program.call(w, input))) {
        Ok(Ok(output)) => RunEnd::Finished { seed, schedule, output },
        Ok(Err(breach)) => RunEnd::Failed {
            seed,
            schedule,
            message: breach.to_string(),
        },
        Err(payload) => RunEnd::Panicked {
            seed,
            schedule,
            payload: panic_text(&*payload),
        },
    }
}

/// `observed!`'s world, as the library-call cases run it.
#[derive(Clone, Copy, Debug)]
pub struct PartsRun;
impl ObservedRun for PartsRun {
    type World = ObservedParts<Recorder>;
    fn run(&self, answers: &[Answer], program: Program<Self::World>, input: &str) -> (RunEnd, Vec<Step>) {
        let recorder = Recorder::new(answers);
        (run(observed! { observer: recorder.clone() }, program, input), recorder.steps())
    }
}

/// `Host` over an observed kernel, as the library-call cases run it.
#[derive(Clone, Copy, Debug)]
pub struct HostRun;
impl ObservedRun for HostRun {
    type World = Host<SystemClock, Observed<Recorder>>;
    fn run(&self, answers: &[Answer], program: Program<Self::World>, input: &str) -> (RunEnd, Vec<Step>) {
        let recorder = Recorder::new(answers);
        (run(Host::with_kernel(Observed::new(recorder.clone())), program, input), recorder.steps())
    }
}

enum Post {}
impl Call for Post {
    const ENTRY: &'static str = "suite.post";
}
const ENOMEM: NonZeroI32 = NonZeroI32::new(12).unwrap();
impl LibraryCall for Post {
    type Handle = u64;
    type Returned = i32;
    type Fails = ByCode;
    const CODES: &'static [Code] = &[("ENOMEM", ENOMEM)];
    const MAY_WAIT: bool = false;
    const MOVES_OWNERSHIP: bool = false;
}
/// Fails with -1 and `errno`.
enum Take {}
impl Call for Take {
    const ENTRY: &'static str = "suite.take";
}
impl LibraryCall for Take {
    type Handle = u64;
    type Returned = i32;
    type Fails = MinusOneErrno;
    const CODES: &'static [Code] = &[("ENOMEM", ENOMEM)];
    const MAY_WAIT: bool = false;
    const MOVES_OWNERSHIP: bool = false;
}
const POST: Site<Post> = Site::__new("suite.labelled");
const POINT: Site<Point> = Site::__new("suite.point");

/// How long a wrapper may take to let a second call through.
const FREE_WITHIN: Duration = Duration::from_secs(2);

/// Checks a kernel that wraps another: `forwards(|inner| Mine::over(inner))`.
///
/// The inner kernel hears every call, site and point, and leaves as often as it enters, also
/// when a system call unwinds; `errno`
/// is as the call left it; and when the inner one refuses, panics in its enter or gives a verdict
/// worldports rejects, the wrapper holds nothing afterwards: a second call, on another thread,
/// goes through. It is entered, and so left, also when the inner one answers `RunThenReport` or
/// refuses a call that must run ([`TypedCall::enters`]), and the inner one is told the failure the
/// call gave. A count the wrapper got wrong is seen only if it stops a call or panics.
///
/// # Errors
/// The first rule seen broken.
#[expect(clippy::missing_panics_doc, reason = "its one panic is the call under test, and is caught")]
pub fn forwards<K: Kernel>(over: impl Fn(Observed<Recorder>) -> K) -> Result<(), Breach> {
    let case = "forwards";
    let broken = |call, what: String| Err(Breach::Answer { case, call, what });
    let world = |answers: &[Answer]| {
        let recorder = Recorder::new(answers);
        (parts! { kernel: over(Observed::new(recorder.clone())) }, recorder)
    };

    let (w, inner) = world(&[]);
    w.at(POINT).reach();
    set_errno(1);
    w.at(POST).call(7).run(|| {
        set_errno(77);
        5
    });
    let kept = errno();
    let _ = catch_unwind(AssertUnwindSafe(|| w.call::<Post>(7).run(|| panic!("the library panics"))));
    w.call::<Post>(7).run_always(|| 0);
    drop(w.os().eventfd(0, EventfdFlags::empty()).map_err(|source| Breach::Setup { case, call: "os.eventfd", source })?);
    let _ = catch_unwind(AssertUnwindSafe(|| w.os().spin_until_by::<()>(&[], Timestamp::MAX, || panic!("the program's predicate panics"))));
    let steps = inner.steps();
    let heard = |want: fn(&Step) -> bool| steps.iter().filter(|s| want(s)).count();
    let hooks: [(&'static str, usize, usize); 9] = [
        ("SiteObserver::reach_point", heard(|s| matches!(s, Step::Reached { .. })), 1),
        ("SiteObserver::enter_site", heard(|s| matches!(s, Step::EnteredSite { .. })), 1),
        ("SiteObserver::leave_site", heard(|s| matches!(s, Step::LeftSite)), 1),
        ("SiteObserver::enter_call", heard(|s| matches!(s, Step::Entered { entry, .. } if entry == "suite.post")), 3),
        (
            "SiteObserver::leave_call",
            heard(|s| matches!(s, Step::Left { entry, .. } | Step::Unwound { entry } if entry == "suite.post")),
            3,
        ),
        ("CallEnd::unwound", heard(|s| matches!(s, Step::Unwound { entry } if entry == "suite.post")), 1),
        ("Kernel::leave_unwound", heard(|s| matches!(s, Step::Unwound { entry } if entry == "os.spin_until_by")), 1),
        ("Kernel::enter", heard(|s| matches!(s, Step::Entered { entry, .. } if entry == "os.eventfd")), 1),
        ("Kernel::leave", heard(|s| matches!(s, Step::Left { entry, failure: None } if entry == "os.eventfd")), 1),
    ];
    for (hook, heard, want) in hooks {
        if heard != want {
            return broken(hook, format!("reached the inner kernel {heard} times, not {want}"));
        }
    }
    if kept != 77 {
        return broken("SiteObserver::leave_call", format!("left `errno` at {kept}; the call left 77"));
    }

    let (w, inner) = world(&[]);
    w.call::<Take>(7).run(|| {
        set_errno(11);
        -1
    });
    if !inner.steps().iter().any(|s| matches!(s, Step::Left { failure: Some(11), .. })) {
        return broken("CallEnd::failure", format!("the call failed with 11, and the inner kernel was told {:?}", inner.steps().last()));
    }
    for (verdict, always) in [(Verdict::RunThenReport(ENOMEM), false), (Verdict::Refuse(ENOMEM), true), (Verdict::RunThenReport(ENOMEM), true)] {
        let (w, inner) = world(&[Answer {
            entry: "suite.post",
            nth: 1,
            reply: Reply::Verdict(verdict),
        }]);
        // A refused `run_always` is made and left, and then reported by a panic.
        let answer = catch_unwind(AssertUnwindSafe(|| if always { w.call::<Post>(7).run_always(|| 0) } else { w.call::<Post>(7).run(|| 0) })).ok();
        let left = inner.steps().iter().filter(|s| matches!(s, Step::Left { failure: None, .. })).count();
        if (answer, left) != (if always { None } else { Some(12) }, 1) {
            return broken(
                "SiteObserver::leave_call",
                format!(
                    "the inner kernel answered {verdict:?}{}: the call gave {answer:?}, and it was left {left} times",
                    if always { " to a call that must run" } else { "" }
                ),
            );
        }
    }

    let unlisted = Verdict::RunThenReport(NonZeroI32::MIN);
    for reply in [Reply::Verdict(Verdict::Refuse(ENOMEM)), Reply::Panic, Reply::Verdict(unlisted)] {
        let (w, inner) = world(&[
            Answer { entry: "suite.post", nth: 1, reply },
            Answer {
                entry: "os.eventfd",
                nth: 1,
                reply: if reply == Reply::Panic { reply } else { Reply::Verdict(Verdict::Run) },
            },
        ]);
        let _ = catch_unwind(AssertUnwindSafe(|| w.call::<Post>(7).run(|| 0)));
        let _ = catch_unwind(AssertUnwindSafe(|| w.os().eventfd(0, EventfdFlags::empty())));
        let not_made = inner.steps().iter().filter(|s| matches!(s, Step::NotMade { .. })).count();
        if (reply == Reply::Verdict(unlisted)) != (not_made == 1) {
            return broken("SiteObserver::leave_call", format!("after {reply:?} told the inner kernel {not_made} times that the call was not made"));
        }
        let (done, freed) = mpsc::channel();
        thread::spawn(move || {
            w.call::<Post>(7).run(|| 0);
            let _ = w.os().eventfd(0, EventfdFlags::empty());
            let _ = done.send(());
        });
        if freed.recv_timeout(FREE_WITHIN).is_err() {
            return broken(
                "SiteObserver::enter_call",
                format!("holds something after the inner kernel's {reply:?}: the next call did not go through"),
            );
        }
    }
    Ok(())
}
