//! What every case shares: its name on each breach, the setup calls, and the timing checks of
//! "at once" and "at the deadline", read on the world's own clock.

use core::{fmt::Debug, time::Duration};
use std::{format, io, string::String, sync::Arc};

use super::Breach;
use crate::{AsDescriptor, Clock, Forked, Os, StatusFlag, Threads, Timestamp, World};

/// How far ahead a case's deadline lies when it waits for nothing.
pub(super) const WAIT: Duration = Duration::from_millis(40);

/// How long after its deadline a wait may still answer: a loaded machine's scheduling delay, not
/// a second deadline.
pub(super) const LATE: Duration = Duration::from_secs(2);

/// How long a call that must not wait may take: far less than any wait the case would see.
pub(super) const AT_ONCE: Duration = Duration::from_millis(500);

/// A deadline far enough ahead that a case reaching it has hung: what a wait for something that
/// does come is given.
pub(super) const SOON: Duration = Duration::from_secs(10);

/// How long a plain call on a blocking descriptor may wait before the case frees it: a world that
/// waits then answers late, which the case reports, rather than hanging it.
pub(super) const RESCUE: Duration = Duration::from_secs(1);

/// An answer that can be "nothing yet": `None`, or `Ok(None)`.
pub(super) trait Answer: Debug {
    /// Returns whether the answer is "nothing yet".
    fn nothing_yet(&self) -> bool;
}

impl<T: Debug> Answer for Option<T> {
    fn nothing_yet(&self) -> bool {
        self.is_none()
    }
}

impl<T: Debug> Answer for io::Result<Option<T>> {
    fn nothing_yet(&self) -> bool {
        matches!(self, Ok(None))
    }
}

/// The case being checked: its name, which every breach carries, and its world's clock.
pub(super) struct Case<C> {
    pub(super) name: &'static str,
    pub(super) clock: C,
}

impl<C: Clock> Case<C> {
    /// Returns the case `name`, timed on `clock`.
    pub(super) const fn new(name: &'static str, clock: C) -> Self {
        Self { name, clock }
    }

    /// Returns the value of a call made to set the case up, or the breach that it failed.
    pub(super) fn setup<T>(&self, call: &'static str, r: io::Result<T>) -> Result<T, Breach> {
        r.map_err(|source| Breach::Setup { case: self.name, call, source })
    }

    /// Returns a breach of `call`, which answered `what`.
    pub(super) fn breach(&self, call: &'static str, what: impl Into<String>) -> Breach {
        Breach::Answer {
            case: self.name,
            call,
            what: what.into(),
        }
    }

    /// Returns `Ok` when `holds`, else a breach of `call` described by `what`.
    pub(super) fn ensure(&self, holds: bool, call: &'static str, what: impl FnOnce() -> String) -> Result<(), Breach> {
        if holds { Ok(()) } else { Err(self.breach(call, what())) }
    }

    /// Returns a deadline `ahead` of now on the world's clock.
    pub(super) fn after(&self, ahead: Duration) -> Timestamp {
        self.clock.now() + ahead
    }

    /// Runs `call`, which must answer without waiting, and returns its answer.
    pub(super) fn at_once<T>(&self, call: &'static str, f: impl FnOnce() -> T) -> Result<T, Breach> {
        let start = self.clock.now();
        let answer = f();
        let took = self.clock.now().saturating_since(start);
        self.ensure(took < AT_ONCE, call, || format!("waited {took:?} to answer, where it must answer at once"))?;
        Ok(answer)
    }

    /// Runs `call` with nothing to do, which must answer "nothing yet" at once.
    pub(super) fn nothing_yet<T: Answer>(&self, call: &'static str, f: impl FnOnce() -> T) -> Result<(), Breach> {
        let answer = self.at_once(call, f)?;
        self.ensure(answer.nothing_yet(), call, || format!("answered {answer:?} with nothing to do, not \"nothing yet\""))
    }

    /// Runs `call` with nothing to do and a deadline [`WAIT`] ahead, and then with one already
    /// passed: the first must answer "nothing yet" no sooner than its deadline and within [`LATE`]
    /// of it, the second at once.
    pub(super) fn nothing_by<T: Answer>(&self, call: &'static str, mut f: impl FnMut(Timestamp) -> T) -> Result<(), Breach> {
        let deadline = self.after(WAIT);
        let answer = f(deadline);
        self.at_deadline(call, deadline, &answer)?;
        let passed = self.clock.now();
        self.nothing_yet(call, || f(passed))
    }

    /// Checks `answer`, just given by `call` with nothing to do and `deadline`: "nothing yet", no
    /// sooner than the deadline and within [`LATE`] of it.
    fn at_deadline<T: Answer>(&self, call: &'static str, deadline: Timestamp, answer: &T) -> Result<(), Breach> {
        let at = self.clock.now();
        self.ensure(answer.nothing_yet(), call, || format!("answered {answer:?} with nothing to do, not \"nothing yet\" at its deadline"))?;
        self.ensure(at >= deadline, call, || format!("answered \"nothing yet\" {:?} before its deadline", deadline.saturating_since(at)))?;
        let late = at.saturating_since(deadline);
        self.ensure(late < LATE, call, || format!("answered \"nothing yet\" {late:?} after its deadline"))
    }
}

/// Returns whether `e` carries `Forked`: the refusal of a handle used in a forked child.
pub(super) fn is_forked(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<Forked>())
}

/// Makes `fd` blocking, so a plain call on it shows whether the world waits.
pub(super) fn blocking<W: World>(w: &W, case: &Case<W::Clock>, fd: &(impl AsDescriptor<W::Os> + ?Sized)) -> Result<(), Breach> {
    case.setup("os.fcntl_setfl", w.os().fcntl_setfl(fd, StatusFlag::NonBlock, false))
}

/// Runs `call`, which must answer "nothing yet" at once; a world thread runs `rescue` if it is
/// still waiting after [`RESCUE`], so a world that waits answers late instead of hanging.
pub(super) fn nothing_yet_rescued<W: World, T: Answer>(w: &W, case: &Case<W::Clock>, call: &'static str, f: impl FnOnce() -> T, rescue: impl FnOnce() + Send + 'static) -> Result<(), Breach> {
    rescued(w, case, case.after(RESCUE), rescue, || case.nothing_yet(call, f))?
}

/// Runs `call` as [`Case::nothing_by`] does, on a descriptor whose `_by` form a broken world
/// could leave waiting for ever: a world thread runs `rescue` if a try is still waiting
/// [`RESCUE`] past the latest it may answer, so such a world answers late instead of hanging.
pub(super) fn nothing_by_rescued<W: World, T: Answer, R: Fn() + Send + Sync + 'static>(
    w: &W,
    case: &Case<W::Clock>,
    call: &'static str,
    mut f: impl FnMut(Timestamp) -> T,
    rescue: R,
) -> Result<(), Breach> {
    let rescue = Arc::new(rescue);
    let deadline = case.after(WAIT);
    let again = Arc::clone(&rescue);
    let answer = rescued(w, case, deadline + LATE + RESCUE, move || again(), || f(deadline))?;
    case.at_deadline(call, deadline, &answer)?;
    let passed = case.clock.now();
    rescued(w, case, case.after(RESCUE), move || rescue(), || case.nothing_yet(call, || f(passed)))?
}

/// Runs `f`, a world thread running `rescue` if `f` has not answered by `at`, and returns `f`'s
/// answer once the thread has ended.
fn rescued<W: World, T>(w: &W, case: &Case<W::Clock>, at: Timestamp, rescue: impl FnOnce() + Send + 'static, f: impl FnOnce() -> T) -> Result<T, Breach> {
    let threads = w.threads().clone();
    let mut rescuer = case.setup(
        "threads.spawn",
        w.threads().spawn("case-rescue", move || {
            if threads.park_by(at).is_none() {
                rescue();
            }
        }),
    )?;
    let answer = f();
    w.threads().unpark(&w.threads().thread_of(&rescuer));
    let joined = w.threads().join_by(&mut rescuer, case.after(SOON));
    case.ensure(matches!(joined, Ok(Some(Ok(())))), "threads.join_by", || format!("the rescuing thread ended {joined:?}"))?;
    Ok(answer)
}
