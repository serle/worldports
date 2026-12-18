//! What an observer is told of a call, and what it answers: `TypedCall`, `Verdict`, `CallEnd`.

use core::{cell::Cell, fmt, num::NonZeroI32};
use std::{thread, thread_local};

use super::{Call, Convention, Handle, LibraryCall, facts};

/// A failure a call may be answered with: its name and its code.
pub type Code = (&'static str, NonZeroI32);

/// What a catalogue row says of a call. No fact has a default: forgetting one would be silent.
#[derive(Clone, Copy, Debug)]
pub struct CallFacts {
    /// The failures it may be answered with, by name. Empty for a call that cannot be refused.
    pub codes: &'static [Code],
    /// Whether it may wait for something outside the thread.
    pub may_wait: bool,
    /// Whether it creates something, gives one away, hands one over or destroys one.
    pub moves_ownership: bool,
    /// Whether a simulator may switch threads at it.
    pub scheduling_point: bool,
}

impl CallFacts {
    /// Returns the facts of the contract's own call `entry` (`"fs.sync_all"`), or `None` if it has
    /// no such call: what a fault written as text is checked against when it is loaded.
    #[must_use]
    pub fn system(entry: &str) -> Option<Self> {
        facts::ROWS.iter().find(|(name, _)| *name == entry).map(|(_, facts)| *facts)
    }
    /// Returns the entry of each of the contract's own calls (`"fs.read"`), a part at a time.
    pub fn system_entries() -> impl Iterator<Item = &'static str> {
        facts::ROWS.iter().map(|(name, _)| *name)
    }
}

/// One of the contract's own calls, with the facts its catalogue row states.
pub trait SystemCall: Call {
    /// The row's facts.
    const FACTS: CallFacts;
}

/// The call being made, as an observer is told of it: its catalogue entry, its facts, and its
/// arguments, written only when asked for.
///
/// **The written arguments are for a person, and are no stable form.** The `Display` text is a
/// line for whoever reads a trace. It may hold numbers that belong to one run (a descriptor's
/// number, an address, a process's id, a count of bytes asked for), and its wording and layout
/// may change in any release. Code reads [`entry`](Self::entry), [`handle`](Self::handle),
/// [`site`](Self::site) and the facts, never the text. A journal that must be the same on every
/// run writes its own detail, from names it chooses (a path, a region's name).
#[derive(Clone, Copy)]
pub struct TypedCall<'a> {
    entry: &'static str,
    facts: CallFacts,
    detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result,
    on: Option<u64>,
    site: Option<&'static str>,
    library: bool,
    must_run: bool,
    nests: bool,
}

impl<'a> TypedCall<'a> {
    /// Returns the call `entry` with these facts, whose arguments `detail` writes. For a kernel or
    /// a simulator that tells a call with no type; [`of`](Self::of) and [`system`](Self::system)
    /// read the facts from the type.
    #[inline(always)]
    #[must_use]
    pub const fn new(entry: &'static str, facts: CallFacts, detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result) -> Self {
        Self {
            entry,
            facts,
            detail,
            on: None,
            site: None,
            library: false,
            must_run: false,
            nests: true,
        }
    }
    /// Returns library call `C` on `handle`, as [`PreparedCall`](crate::PreparedCall) describes it.
    ///
    /// For a simulator: one simulated function called by another, with no call announced. A
    /// library starts its calls with [`WorldExt::call`](crate::WorldExt::call).
    #[inline(always)]
    #[must_use]
    pub fn of<C: LibraryCall>(handle: C::Handle, detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result) -> Self {
        Self::library::<C>(handle.number(), None, false, detail)
    }
    /// Returns the contract's own call `C`, with the facts of its row.
    ///
    /// For a kernel or a simulator that tells the calls of its own parts. A call that cannot fail
    /// (`system::<clock_calls::Now>`) is told as not refusable, since its row lists no failure.
    #[inline(always)]
    #[must_use]
    pub const fn system<C: SystemCall>(detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result) -> Self {
        Self::new(C::ENTRY, C::FACTS, detail)
    }
    /// Returns library call `C` on `on`.
    #[inline(always)]
    pub(super) const fn library<C: LibraryCall>(on: Option<u64>, site: Option<&'static str>, must_run: bool, detail: &'a dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result) -> Self {
        let facts = CallFacts {
            codes: C::CODES,
            may_wait: C::MAY_WAIT,
            moves_ownership: C::MOVES_OWNERSHIP,
            scheduling_point: true,
        };
        Self {
            entry: C::ENTRY,
            facts,
            detail,
            on,
            site,
            library: true,
            must_run,
            nests: true,
        }
    }
    /// Returns the call marked as made whatever is answered.
    #[inline(always)]
    #[must_use]
    pub const fn always(mut self) -> Self {
        self.must_run = true;
        self
    }
    /// Returns the call marked as labelled by `site`. For a simulator or a kernel that is told a
    /// system call's site first, by its `enter_site`.
    #[inline(always)]
    #[must_use]
    pub const fn labelled(mut self, site: &'static str) -> Self {
        self.site = Some(site);
        self
    }
    /// Returns the call marked as async: it may end on another thread and in any order, and
    /// `pair` is the number its enter and its leave share.
    #[inline(always)]
    #[must_use]
    pub const fn unnested(mut self, pair: u64) -> Self {
        self.on = Some(pair);
        self.nests = false;
        self
    }

    /// Returns the call's catalogue entry (`os.munmap`, `ibverbs.post_send`).
    #[inline(always)]
    #[must_use]
    pub const fn entry(&self) -> &'static str {
        self.entry
    }
    /// Returns whether this is the call `C`: `call.is::<rdma::post_send>()`, where a misspelt name
    /// does not compile.
    #[must_use]
    pub fn is<C: Call>(&self) -> bool {
        self.entry == C::ENTRY
    }
    /// Returns the site the call is labelled with (`"quotes.publish"`), or `None`.
    ///
    /// A test's observer is told it for every call. A `World` or a
    /// `Kernel` is told it for a library call; for a system call it has just been told the site by
    /// its `enter_site`.
    #[must_use]
    pub const fn site(&self) -> Option<&'static str> {
        self.site
    }
    /// Returns what the call is made on as a plain number, or `None` for a call made on nothing.
    /// For a call that does not nest, the number that pairs its enter with its leave.
    #[must_use]
    pub const fn handle(&self) -> Option<u64> {
        self.on
    }
    /// Returns whether worldports would accept `verdict`: `Refuse` needs a call that can be
    /// refused and a listed code; `RunThenReport` also needs a library call that does not move
    /// ownership.
    #[inline]
    #[must_use]
    pub fn allows(&self, verdict: Verdict) -> bool {
        let listed = |code| self.refusable() && self.facts.codes.iter().any(|(_, c)| *c == code);
        match verdict {
            Verdict::Run => true,
            Verdict::Refuse(code) => listed(code),
            Verdict::RunThenReport(code) => self.library && !self.facts.moves_ownership && listed(code),
        }
    }
    /// Returns whether the call goes on after `verdict`, and so is left exactly once: false for a
    /// `Refuse`, except of a call that must run.
    ///
    /// A wrapper asks it with the answer of the observer inside it, and only then takes what it
    /// holds for the length of the call.
    #[inline]
    #[must_use]
    pub const fn enters(&self, verdict: Verdict) -> bool {
        self.must_run || !matches!(verdict, Verdict::Refuse(_))
    }
    /// Returns whether some refusal is allowed: false for `run_always`, and for a call with no
    /// codes.
    #[inline(always)]
    #[must_use]
    pub const fn refusable(&self) -> bool {
        !self.must_run && !self.facts.codes.is_empty()
    }
    /// Returns whether the call is made whatever is answered (`run_always`).
    #[must_use]
    pub const fn must_run(&self) -> bool {
        self.must_run
    }
    /// Returns the failures the entry lists, by name.
    #[must_use]
    pub const fn codes(&self) -> &'static [Code] {
        self.facts.codes
    }
    /// Returns the verdict that refuses the call with the failure `name`.
    ///
    /// # Panics
    ///
    /// If the entry lists no such failure, or the call must run: it would be made whatever was
    /// answered, and the failure would never happen. On a thread that is already unwinding it
    /// answers [`Verdict::Run`] instead, since a second panic ends the process.
    #[must_use]
    #[track_caller]
    pub fn refusal(&self, name: &str) -> Verdict {
        match self.facts.codes.iter().find(|(n, _)| *n == name) {
            Some((_, code)) if !self.must_run => Verdict::Refuse(*code),
            _ if thread::panicking() => Verdict::Run,
            Some(_) => self.cannot_refuse(),
            None => panic!("`{}` has no failure `{name}`; its failures: {}", self.entry, Names(self.facts.codes)),
        }
    }
    /// Returns whether the call ends before anything begun after it on its thread: false for an
    /// async call.
    #[must_use]
    pub const fn nests(&self) -> bool {
        self.nests
    }
    /// Returns whether the call may wait for something outside the thread.
    #[must_use]
    pub const fn may_wait(&self) -> bool {
        self.facts.may_wait
    }
    /// Returns whether the call creates something, gives one away, hands one over or destroys one.
    #[must_use]
    pub const fn moves_ownership(&self) -> bool {
        self.facts.moves_ownership
    }
    /// Returns whether the call is a scheduling point: a simulator may switch threads at it. True
    /// for every library call, at its enter and at its leave.
    #[must_use]
    pub const fn is_scheduling_point(&self) -> bool {
        self.facts.scheduling_point
    }

    /// Says that a call which must run was answered with something else, so that a fault that
    /// never happened does not pass for one that did. Silent on a thread already unwinding.
    #[doc(hidden)]
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn ignored(&self) {
        if !thread::panicking() {
            self.cannot_refuse()
        }
    }
    #[track_caller]
    fn cannot_refuse(&self) -> ! {
        panic!("`{}` is made whatever is answered: it cannot be refused; ask `call.refusable()`", self.entry)
    }
    /// Panics for a verdict [`allows`](Self::allows) rejects, naming the entry.
    #[doc(hidden)]
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn reject(&self, verdict: Verdict) -> ! {
        let (Verdict::Refuse(code) | Verdict::RunThenReport(code)) = verdict else {
            unreachable!("`Run` is always allowed")
        };
        if !self.refusable() {
            panic!("`{}` cannot be answered with a failure ({verdict:?}): ask `call.allows(..)` first", self.entry)
        }
        if matches!(verdict, Verdict::RunThenReport(_)) && !self.library {
            panic!("`{}` is a system call: it can be refused, not made and then reported as failed", self.entry)
        }
        if matches!(verdict, Verdict::RunThenReport(_)) && self.facts.moves_ownership {
            panic!("`{}` moves ownership: it cannot be made and then reported as failed", self.entry)
        }
        panic!("`{}` has no failure {code}; its failures: {}", self.entry, Names(self.facts.codes))
    }
}

/// `ENOMEM (12), EINVAL (22)`.
struct Names(&'static [Code]);
impl fmt::Display for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        for (i, (name, code)) in self.0.iter().enumerate() {
            write!(f, "{}{name} ({code})", if i == 0 { "" } else { ", " })?;
        }
        Ok(())
    }
}

/// Writes the call's arguments (`0x7f…+0x2000 0..4096`), the work done only now. The text is for
/// a person: it may name numbers of this run, and its form is not kept between releases.
impl fmt::Display for TypedCall<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (self.detail)(f)
    }
}

impl fmt::Debug for TypedCall<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {self}", self.entry)
    }
}

/// What an observer answers to a call about to be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verdict {
    /// Make it.
    Run,
    /// Do not make it; report this failure.
    Refuse(NonZeroI32),
    /// Make it, then report this failure in place of its answer.
    RunThenReport(NonZeroI32),
}

/// How a library call ended, as a `World` or a `Kernel` is told.
#[derive(Clone, Copy)]
pub struct CallEnd<'a>(End<'a>);
#[derive(Clone, Copy)]
enum End<'a> {
    Returned(&'a dyn Fn() -> Option<NonZeroI32>),
    Known(Option<NonZeroI32>),
    Unwound,
    NotMade,
}
impl<'a> CallEnd<'a> {
    #[inline(always)]
    pub(super) const fn asked(code: &'a dyn Fn() -> Option<NonZeroI32>) -> Self {
        Self(End::Returned(code))
    }
    /// Returns the end of library call `C` that gave `answer`: `fails` is asked at once, so before
    /// anything else that may change `errno`.
    ///
    /// For a simulator that tells a call nobody announced, with [`TypedCall::of`]; worldports builds
    /// the end of every call made through the world.
    #[must_use]
    pub fn returned<C: LibraryCall>(fails: &C::Fails, answer: &C::Returned) -> Self {
        Self(End::Known(asking(|| fails.code(answer))))
    }
    /// Returns the end of a call that panicked. For a simulator, as [`returned`](Self::returned).
    #[must_use]
    pub const fn panicked() -> Self {
        Self(End::Unwound)
    }
    /// Returns the end of a call whose verdict was rejected. For a simulator, as
    /// [`returned`](Self::returned).
    #[must_use]
    pub const fn not_made() -> Self {
        Self(End::NotMade)
    }

    /// Returns the failure code of a call that returned a failure.
    ///
    /// The first to ask makes worldports ask the call's convention, and the answer is kept, so
    /// every observer in a chain is told the same one. Ask before doing anything that may change
    /// `errno`.
    #[must_use]
    pub fn failure(&self) -> Option<NonZeroI32> {
        match self.0 {
            End::Returned(code) => code(),
            End::Known(code) => code,
            End::Unwound | End::NotMade => None,
        }
    }
    /// Returns whether the call panicked.
    #[must_use]
    pub const fn unwound(&self) -> bool {
        matches!(self.0, End::Unwound)
    }
    /// Returns whether the call was made: false after a verdict worldports rejected.
    #[must_use]
    pub const fn made(&self) -> bool {
        !matches!(self.0, End::NotMade)
    }
}
impl fmt::Debug for CallEnd<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            End::Returned(_) | End::Known(_) => "Returned",
            End::Unwound => "Unwound",
            End::NotMade => "NotMade",
        })
    }
}

thread_local! {
    /// How many conventions this thread is asking.
    static ASKING: Cell<u32> = const { Cell::new(0) };
}

/// Asks a convention, with the thread marked for that time.
pub(super) fn asking<T>(ask: impl FnOnce() -> T) -> T {
    struct Asked;
    impl Drop for Asked {
        fn drop(&mut self) {
            ASKING.set(ASKING.get() - 1);
        }
    }
    ASKING.set(ASKING.get() + 1);
    let _asked = Asked;
    ask()
}

/// Returns whether this thread is asking a convention for a failure's code, or making a failed
/// answer. A world call made meanwhile is told to nobody: a simulator asks this at the top of its
/// enter.
#[must_use]
pub fn asking_convention() -> bool {
    ASKING.get() != 0
}

/// The facts of the catalogue's own entry `entry`.
pub(super) const fn facts_of(entry: &str) -> CallFacts {
    let mut i = 0;
    while i < facts::ROWS.len() {
        if same(facts::ROWS[i].0, entry) {
            return facts::ROWS[i].1;
        }
        i += 1;
    }
    panic!("a catalogue entry states no facts: add its row to `facts::ROWS`")
}

pub(super) const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}
