//! `ListedCase`: one case of the list, as data and as a function to run.

use core::fmt;

use super::{Breach, ChildEnd, Forker, LoaderProbe, LoaderSet, NotRun, Served, XdpLink, exercised::EXERCISED};
use crate::{Part, PartMethod, World};

/// A forker lent as a trait object, for a case written over `&impl Forker`.
pub(super) struct Lent<'a>(pub(super) &'a dyn Forker);

impl Forker for Lent<'_> {
    fn run_in_child(&self, check: &mut dyn FnMut() -> Result<(), Breach>) -> ChildEnd {
        self.0.run_in_child(check)
    }
}

/// How a case is run: on the world alone, with a forker, or on a probe.
enum Run<W> {
    Plain(fn(&W) -> Result<(), Breach>),
    Forking(fn(&W, &dyn Forker) -> Result<(), Breach>),
    OnLibrary(fn(&W, LoaderProbe<'_>) -> Result<(), Breach>),
    OnSet(fn(&W, LoaderSet<'_>) -> Result<(), Breach>),
    OnLink(fn(&W, XdpLink<'_>) -> Result<(), Breach>),
}

impl<W> Clone for Run<W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<W> Copy for Run<W> {}

/// One conformance case as [`cases`](super::cases), [`fork_cases`](super::fork_cases) and
/// [`probe_cases`](super::probe_cases) list it, as data and as a function to run on a world `W`.
///
/// The data: its name, the calls it requires and the calls it exercises, and what it asks of
/// the world's clock, of the process and of its caller.
///
/// ```
/// use worldports::{Part, World, conformance::ListedCase};
///
/// /// What the suite says of one case, whatever the world: the world's type only says which
/// /// world the case's function runs on.
/// fn rename_noreplace_needs_files<W: World>() {
///     let case = ListedCase::<W>::named("rename_noreplace").expect("a listed case");
///     assert!(case.requires().contains(&"fs.rename_at"));
///     assert!(case.exercises().contains(&"fs.remove_file"));
///     assert_eq!(case.needs().collect::<Vec<_>>(), [Part::FS, Part::RANDOM]);
///     assert!(!case.waits() && !case.forks() && !case.needs_own_process() && !case.takes_probe());
/// }
/// ```
pub struct ListedCase<W> {
    name: &'static str,
    requires: &'static [&'static str],
    waits: bool,
    alone: bool,
    run: Run<W>,
}

impl<W> Clone for ListedCase<W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<W> Copy for ListedCase<W> {}

impl<W> fmt::Debug for ListedCase<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListedCase")
            .field("name", &self.name)
            .field("requires", &self.requires)
            .field("exercises", &self.exercises())
            .field("waits", &self.waits)
            .field("forks", &self.forks())
            .field("alone", &self.alone)
            .field("takes_probe", &self.takes_probe())
            .finish()
    }
}

impl<W> ListedCase<W> {
    /// Returns the case `name`, which takes only the world.
    pub(super) const fn plain(name: &'static str, run: fn(&W) -> Result<(), Breach>, requires: &'static [&'static str]) -> Self {
        Self {
            name,
            requires,
            waits: false,
            alone: false,
            run: Run::Plain(run),
        }
    }

    /// Returns the case `name`, which forks, and so has its process to itself.
    pub(super) const fn forking(name: &'static str, run: fn(&W, &dyn Forker) -> Result<(), Breach>, requires: &'static [&'static str]) -> Self {
        Self {
            name,
            requires,
            waits: false,
            alone: true,
            run: Run::Forking(run),
        }
    }

    /// Returns the case `name`, which looks at a library the caller's loader holds.
    pub(super) const fn on_library(name: &'static str, run: fn(&W, LoaderProbe<'_>) -> Result<(), Breach>) -> Self {
        Self {
            name,
            requires: &[],
            waits: false,
            alone: false,
            run: Run::OnLibrary(run),
        }
    }

    /// Returns the case `name`, which looks at a set of libraries the caller's loader opened.
    pub(super) const fn on_set(name: &'static str, run: fn(&W, LoaderSet<'_>) -> Result<(), Breach>) -> Self {
        Self {
            name,
            requires: &[],
            waits: false,
            alone: false,
            run: Run::OnSet(run),
        }
    }

    /// Returns the case `name`, which moves frames over a link the caller gives
    /// ([`Served::xdp_link`]) and requires the calls `requires`.
    pub(super) const fn on_link(name: &'static str, run: fn(&W, XdpLink<'_>) -> Result<(), Breach>, requires: &'static [&'static str]) -> Self {
        Self {
            name,
            requires,
            waits: false,
            alone: false,
            run: Run::OnLink(run),
        }
    }

    /// Returns the case marked as waiting on the world's clock.
    pub(super) const fn waiting(mut self) -> Self {
        self.waits = true;
        self
    }

    /// Returns the case marked as needing its process to itself.
    pub(super) const fn alone(mut self) -> Self {
        self.alone = true;
        self
    }

    /// Returns the case's name: the name of its function in this module (`rename_noreplace`).
    ///
    /// Three pairs of cases write a shorter name in their breaches
    /// (`os_nothing_yet_is_none` writes `nothing_yet_is_none`), so match a breach to its case
    /// by this name, not by [`Breach::case`].
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the calls the case requires, by entry name (`fs.rename_at`), sorted: the calls
    /// that can fail and whose answers the case reads. On a world that leaves any one of them
    /// unserved, the case answers a breach for which [`Breach::is_unserved`] holds.
    ///
    /// Each is a method of a part's trait ([`PartMethod::of_entry`]). A call that cannot fail is
    /// not among them (`os.futex_wake`, `threads.lock`): every world has it. Nor is a call whose
    /// answer the case does not read, such as the removal of its files. Both are among the
    /// calls the case [`exercises`](Self::exercises).
    #[must_use]
    pub const fn requires(&self) -> &'static [&'static str] {
        self.requires
    }

    /// Returns every call the case makes, by entry name, sorted: the calls it
    /// [`requires`](Self::requires), and with them the calls that cannot fail, the ones whose
    /// answers it does not read, and the ones a provided method makes for it.
    ///
    /// The list is a measurement, not a reading of the case: the case was run on the reference
    /// parts over a kernel that notes every call it is told of, with a threads part and an
    /// environment that note their own methods, and the repository's tests fail when a run and
    /// this list differ. So
    /// it is what the case makes on a world built as the reference parts are, where
    /// `net.recv_by` is told as itself and not as the look and the wait it is made of. Three
    /// kinds of call are not in it:
    ///
    /// - a method that tells a kernel nothing and is no method of `Threads` or `Env`
    ///   (`fs.reader`, `os.fork_guard`, `loader.issuer`), which the measurement cannot see;
    /// - a method of a resource ([`Resource`](crate::Resource)), for the same reason;
    /// - a call made only in a forked child, whose notes die with it.
    ///
    /// ```
    /// use worldports::{World, conformance::ListedCase};
    ///
    /// fn the_condvar_case_makes_a_lock<W: World>() {
    ///     let case = ListedCase::<W>::named("threads_condvar").expect("a listed case");
    ///     // A lock cannot be unserved, so the case does not require it; it exercises it.
    ///     assert!(!case.requires().contains(&"threads.lock") && case.exercises().contains(&"threads.lock"));
    ///     assert!(case.requires().iter().all(|call| case.exercises().contains(call)));
    /// }
    /// ```
    #[must_use]
    pub fn exercises(&self) -> &'static [&'static str] {
        EXERCISED.binary_search_by_key(&self.name, |(case, _)| case).map_or(&[], |at| EXERCISED[at].1)
    }

    /// Returns the parts the case needs: the parts of the calls it [`requires`](Self::requires),
    /// in the order of [`Part::ALL`]. None for a case that makes only calls that cannot fail.
    pub fn needs(&self) -> impl Iterator<Item = Part> + use<W> {
        let requires = self.requires;
        Part::ALL.into_iter().filter(move |part| requires.iter().any(|call| Part::of_entry(call) == Some(*part)))
    }

    /// Returns whether the case needs the world's clock to move while its thread waits: it
    /// waits for a deadline with nothing to wake it, or a thread of its own sleeps.
    ///
    /// Real time moves; a simulator that schedules its threads moves its clock when all of them
    /// are blocked; a clock moved by hand moves only if another thread advances it meanwhile. On
    /// a world whose clock does not move, such a case never returns.
    #[must_use]
    pub const fn waits(&self) -> bool {
        self.waits
    }

    /// Returns whether the case forks: it is run with [`run_forked`](Self::run_forked).
    #[must_use]
    pub const fn forks(&self) -> bool {
        matches!(self.run, Run::Forking(_))
    }

    /// Returns whether the case needs the process to itself: it subscribes to signals and
    /// raises them in this process, or it forks, so its answer depends on what else the process
    /// is doing. Under a test runner that gives each test a process (nextest), every test has it.
    #[must_use]
    pub const fn needs_own_process(&self) -> bool {
        self.alone
    }

    /// Returns whether the case looks at something of the world's that its caller makes for it
    /// (a library the loader holds, a set it opened): a case of
    /// [`probe_cases`](super::probe_cases). It is run through a [`Served`] that holds the probe,
    /// with [`Served::outcome`] or [`Served::check`].
    #[must_use]
    pub const fn takes_probe(&self) -> bool {
        matches!(self.run, Run::OnLibrary(_) | Run::OnSet(_) | Run::OnLink(_))
    }

    /// Runs the case on `w`.
    ///
    /// # Errors
    ///
    /// The first rule the case saw broken, as a [`Breach`].
    ///
    /// # Panics
    ///
    /// For a case that forks ([`forks`](Self::forks)) or takes a probe
    /// ([`takes_probe`](Self::takes_probe)), which no case of [`cases`](super::cases) does.
    pub fn run(&self, w: &W) -> Result<(), Breach> {
        match self.run {
            Run::Plain(run) => run(w),
            Run::Forking(_) => panic!("`{}` forks: run it with `run_forked` and a forker", self.name),
            Run::OnLibrary(_) | Run::OnSet(_) | Run::OnLink(_) => panic!("`{}` takes a probe: run it with `Served::outcome`", self.name),
        }
    }

    /// Runs the case on `w`, its check in a forked copy of the process through `forker` if it is
    /// a case that forks.
    ///
    /// # Errors
    ///
    /// The first rule the case saw broken, as a [`Breach`].
    ///
    /// # Panics
    ///
    /// For a case that takes a probe ([`takes_probe`](Self::takes_probe)), which no case of
    /// [`cases`](super::cases) or [`fork_cases`](super::fork_cases) does.
    pub fn run_forked(&self, w: &W, forker: &dyn Forker) -> Result<(), Breach> {
        match self.run {
            Run::Plain(run) => run(w),
            Run::Forking(run) => run(w, forker),
            Run::OnLibrary(_) | Run::OnSet(_) | Run::OnLink(_) => panic!("`{}` takes a probe: run it with `Served::outcome`", self.name),
        }
    }

    /// Returns what the case takes that `given` does not hold, or `None`.
    pub(super) const fn lacks(&self, given: &Served<'_>) -> Option<NotRun> {
        match self.run {
            Run::Forking(_) if given.forker.is_none() => Some(NotRun::NoForker),
            Run::OnLibrary(_) if given.loader_probe.is_none() => Some(NotRun::NoLoaderProbe),
            Run::OnSet(_) if given.loader_set.is_none() => Some(NotRun::NoLoaderSet),
            Run::OnLink(_) if given.xdp_link.is_none() => Some(NotRun::NoXdpLink),
            _ => None,
        }
    }

    /// Runs the case on `w` with what `given` holds for it beyond the world, or says what it
    /// takes that `given` lacks.
    pub(super) fn run_given(&self, w: &W, given: &Served<'_>) -> Result<Result<(), Breach>, NotRun> {
        match self.run {
            Run::Plain(run) => Ok(run(w)),
            Run::Forking(run) => given.forker.map(|forker| run(w, forker)).ok_or(NotRun::NoForker),
            Run::OnLibrary(run) => given.loader_probe.map(|probe| run(w, probe)).ok_or(NotRun::NoLoaderProbe),
            Run::OnSet(run) => given.loader_set.map(|set| run(w, set)).ok_or(NotRun::NoLoaderSet),
            Run::OnLink(run) => given.xdp_link.map(|link| run(w, link)).ok_or(NotRun::NoXdpLink),
        }
    }
}

impl<W: World> ListedCase<W> {
    /// Returns the listed case named `name`, of any of the three lists, or `None`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::all().find(|case| case.name == name)
    }

    /// Returns every listed case: the plain ones, then the ones that fork, then the ones that
    /// take a probe.
    pub(super) fn all() -> impl Iterator<Item = Self> {
        super::cases::<W>().chain(super::fork_cases::<W>()).chain(super::probe_cases::<W>()).chain(super::link_cases::<W>())
    }

    /// Returns the listed cases that exercise `method`: the ones whose
    /// [`exercises`](Self::exercises) name its entry. None for a method no case is known to
    /// make.
    ///
    /// What a world's lint does with it: a call the world serves is held to a test, and a case
    /// of the suite that makes the call and runs on the world is one.
    ///
    /// ```
    /// use worldports::{PartMethod, World, conformance::ListedCase};
    ///
    /// /// The names of the cases that make the call `entry`.
    /// fn covering<W: World>(entry: &str) -> Vec<&'static str> {
    ///     let method = PartMethod::of_entry(entry).expect("a method of a part");
    ///     ListedCase::<W>::exercising(method).map(|case| case.name()).collect()
    /// }
    ///
    /// fn check<W: World>() {
    ///     assert_eq!(covering::<W>("os.page_size"), ["os_page_size"]);
    ///     assert!(covering::<W>("threads.mutex").contains(&"threads_condvar"));
    ///     assert!(covering::<W>("os.nvme_identify").is_empty()); // no case makes it
    /// }
    /// ```
    pub fn exercising(method: &PartMethod) -> impl Iterator<Item = Self> + use<W> {
        let entry = method.entry();
        Self::all().filter(move |case| case.exercises().contains(&entry))
    }
}
