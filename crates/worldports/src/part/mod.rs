//! `Part`: the parts of a world as data, and every method of each part's trait.

mod resource;
mod resource_rows;
mod rows;

use core::fmt::{self, Write as _};

pub use self::resource::{Resource, ResourceMethod};

/// One part of a world: one trait of the contract, whose calls are named `<part>.<method>`.
///
/// The parts are data so that a tool can ask what a part is made of without reading the
/// traits' source: a simulator's lint checks that its world answers every method, a test checks
/// that a fault names a real call, and the conformance suite says which parts a case needs.
///
/// ```
/// use worldports::{MethodBody, Part};
///
/// assert_eq!(Part::FS.name(), "fs");
/// assert_eq!(Part::FS.trait_name(), "Fs");
/// let rename = Part::FS.method("rename_at").expect("a method of `Fs`");
/// assert_eq!(rename.entry(), "fs.rename_at");
/// assert_eq!(rename.body(), MethodBody::Unsupported);
/// assert_eq!(Part::of_entry("os.futex_wake"), Some(Part::OS));
/// ```
///
/// **What a lint in another crate does with it.** A simulator's lint asks, of each method of
/// each part, whether the simulator's own part answers it, and fails on a method that is
/// required or left to the default by mistake. The list of what the simulator answers is the
/// lint's own (read from its source, or written by hand); the list of what there is to answer
/// is here, for the release the simulator builds on:
///
/// ```
/// use worldports::{MethodBody, Part, PartMethod};
///
/// /// The `Os` calls a simulator's own part writes out.
/// const ANSWERED: &[&str] = &["os.getpid", "os.futex_wait_by", "os.futex_wake", "os.poll", "os.poll_by"];
///
/// /// The calls of `part` the simulator leaves to a default that refuses: each is either a
/// /// call its programs never make, or a call it forgot.
/// fn unanswered(part: Part) -> impl Iterator<Item = &'static PartMethod> {
///     part.methods().iter().filter(|m| m.body() == MethodBody::Unsupported && !ANSWERED.contains(&m.entry()))
/// }
///
/// assert!(unanswered(Part::OS).any(|m| m.entry() == "os.eventfd"));
/// assert!(unanswered(Part::OS).all(|m| m.entry() != "os.poll"));
/// // A name the lint was given that is no method at all is a mistake in the lint's own list.
/// assert!(ANSWERED.iter().all(|entry| PartMethod::of_entry(entry).is_some()));
/// assert!(PartMethod::of_entry("os.pol").is_none());
/// ```
///
/// The rows are generated from the traits' source, and a check fails when a trait and its rows
/// differ. The `World` trait's own methods (the cells, the site hooks) and the methods of what a
/// part hands out (a mapping, a fork guard, an atomic) are no part's: [`Resource`] lists them.
///
/// A part is a constant, not an enum's variant: a variant named as its trait is (`Fs`) would
/// make the compiler write `worldports::Fs` wherever a message names the trait.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Part(u8);

/// Each part's name, its trait's name and its methods, in the order of [`Part::ALL`].
const PARTS: [(&str, &str, &[PartMethod]); 11] = [
    ("clock", "Clock", rows::CLOCK),
    ("fs", "Fs", rows::FS),
    ("env", "Env", rows::ENV),
    ("os", "Os", rows::OS),
    ("net", "Net", rows::NET),
    ("processes", "Processes", rows::PROCESSES),
    ("signals", "Signals", rows::SIGNALS),
    ("shm", "Shm", rows::SHM),
    ("loader", "Loader", rows::LOADER),
    ("random", "Random", rows::RANDOM),
    ("threads", "Threads", rows::THREADS),
];

impl Part {
    /// `Clock`: the deadline clock, the cycle counter and sleeps.
    pub const CLOCK: Self = Self(0);
    /// `Fs`: files and directories.
    pub const FS: Self = Self(1);
    /// `Env`: the arguments, the variables and the working directory.
    pub const ENV: Self = Self(2);
    /// `Os`: kernel objects other than file contents.
    pub const OS: Self = Self(3);
    /// `Net`: sockets and the network's facts.
    pub const NET: Self = Self(4);
    /// `Processes`: child processes and their pipes.
    pub const PROCESSES: Self = Self(5);
    /// `Signals`: subscriptions and deliveries.
    pub const SIGNALS: Self = Self(6);
    /// `Shm`: named shared memory.
    pub const SHM: Self = Self(7);
    /// `Loader`: the dynamic linker.
    pub const LOADER: Self = Self(8);
    /// `Random`: randomness.
    pub const RANDOM: Self = Self(9);
    /// `Threads`: threads and what they wait on.
    pub const THREADS: Self = Self(10);

    /// Every part, in the order a world names them.
    pub const ALL: [Self; 11] = [
        Self::CLOCK,
        Self::FS,
        Self::ENV,
        Self::OS,
        Self::NET,
        Self::PROCESSES,
        Self::SIGNALS,
        Self::SHM,
        Self::LOADER,
        Self::RANDOM,
        Self::THREADS,
    ];

    /// Returns the part's name: the word before the dot of its entries (`fs`), and the name of
    /// the world's accessor for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        PARTS[self.0 as usize].0
    }

    /// Returns the name of the part's trait (`Fs`).
    #[must_use]
    pub const fn trait_name(self) -> &'static str {
        PARTS[self.0 as usize].1
    }

    /// Returns every method of the part's trait, in the order the trait writes them.
    #[must_use]
    pub const fn methods(self) -> &'static [PartMethod] {
        PARTS[self.0 as usize].2
    }

    /// Returns the method `name` of the part's trait (`"rename_at"`), or `None` if it has none.
    #[must_use]
    pub fn method(self, name: &str) -> Option<&'static PartMethod> {
        self.methods().iter().find(|m| m.name == name)
    }

    /// Returns the part named `name` (`"fs"`), or `None`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Returns the part whose name is the word before the dot of `entry` (`"fs.read"`), whether
    /// or not the part has such a method; `None` for an entry of no part (a library's).
    #[must_use]
    pub fn of_entry(entry: &str) -> Option<Self> {
        Self::named(entry.split_once('.')?.0)
    }
}

/// Writes the part as its constant is named (`Part::FS`).
impl fmt::Debug for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Part::")?;
        self.name().chars().try_for_each(|c| f.write_char(c.to_ascii_uppercase()))
    }
}

/// Writes the part's name (`fs`).
impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a part's trait gives a method that an implementation does not write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MethodBody {
    /// Nothing: every implementation writes the method.
    Required,
    /// The contract's default for a call that can fail: it answers `Unsupported`, so a world
    /// that leaves the method out does not serve the call.
    Unsupported,
    /// Any other body. Most answer from the trait's other methods, so a world that leaves the
    /// method out still serves the call (`net.recv_by` looks and waits through `net.recv` and
    /// `net.poll_by`). The loader's are answers of the method's own: `loader.open` answers that
    /// the library is absent.
    Provided,
}

/// One method of a part's trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PartMethod {
    part: Part,
    name: &'static str,
    entry: &'static str,
    body: MethodBody,
    deadline: bool,
}

impl PartMethod {
    /// Returns the row of `part`'s method `name`; the generated rows write it.
    const fn new(part: Part, name: &'static str, entry: &'static str, body: MethodBody) -> Self {
        Self {
            part,
            name,
            entry,
            body,
            deadline: false,
        }
    }

    /// Returns the row marked as taking a deadline.
    const fn with_deadline(mut self) -> Self {
        self.deadline = true;
        self
    }

    /// Returns the part whose trait has the method.
    #[must_use]
    pub const fn part(&self) -> Part {
        self.part
    }

    /// Returns the method's name in its trait (`rename_at`).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the method's entry name, `<part>.<method>` (`fs.rename_at`): the name the sites,
    /// the catalogue's facts and a breach use for the call.
    #[must_use]
    pub const fn entry(&self) -> &'static str {
        self.entry
    }

    /// Returns what the trait gives the method when an implementation leaves it out.
    #[must_use]
    pub const fn body(&self) -> MethodBody {
        self.body
    }

    /// Returns whether an implementation may leave the method out: false for a required one.
    #[must_use]
    pub const fn has_default(&self) -> bool {
        !matches!(self.body, MethodBody::Required)
    }

    /// Returns whether the method takes a deadline: a [`Timestamp`](crate::Timestamp) on the
    /// world's clock past which it answers "nothing yet" instead of waiting on. Read from the
    /// signature, not from the name; today these are the methods named `…_by`, and
    /// `clock.sleep_by_async`.
    ///
    /// ```
    /// use worldports::{Part, PartMethod};
    ///
    /// assert!(PartMethod::of_entry("os.poll_by").is_some_and(PartMethod::takes_deadline));
    /// assert!(PartMethod::of_entry("os.poll").is_some_and(|m| !m.takes_deadline()));
    /// // What a simulator's lint asks: is every wait with a deadline answered on its own clock?
    /// let timed = Part::THREADS.methods().iter().filter(|m| m.takes_deadline()).map(PartMethod::name);
    /// assert_eq!(timed.collect::<Vec<_>>(), ["join_by", "park_by", "lock_by", "condvar_wait_by", "barrier_wait_by"]);
    /// ```
    #[must_use]
    pub const fn takes_deadline(&self) -> bool {
        self.deadline
    }

    /// Returns the facts the catalogue states of the call (its failures, whether it may wait,
    /// whether it moves ownership, whether a simulator may switch threads at it), or `None` for
    /// a method that is no catalogue entry: one that makes no call a kernel is told of
    /// (`fs.reader`, `net.now`).
    ///
    /// ```
    /// use worldports::PartMethod;
    ///
    /// let wait = PartMethod::of_entry("os.poll_by").expect("a method of `Os`");
    /// assert!(wait.facts().is_some_and(|facts| facts.may_wait));
    /// // A call that opens a descriptor lists the two limits on them.
    /// let opens = |entry: &str| PartMethod::of_entry(entry).and_then(PartMethod::facts).is_some_and(|f| f.codes.iter().any(|(name, _)| *name == "EMFILE"));
    /// assert!(opens("os.eventfd") && !opens("os.poll"));
    /// assert!(PartMethod::of_entry("fs.reader").expect("a method of `Fs`").facts().is_none());
    /// ```
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    #[must_use]
    pub fn facts(&self) -> Option<crate::CallFacts> {
        crate::CallFacts::system(self.entry)
    }

    /// Returns the method with the entry name `entry` (`"fs.rename_at"`), or `None` if no
    /// part's trait has it.
    #[must_use]
    pub fn of_entry(entry: &str) -> Option<&'static Self> {
        let (part, name) = entry.split_once('.')?;
        Part::named(part)?.method(name)
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use std::{collections::BTreeSet, format, vec::Vec};

    use super::{MethodBody, Part, PartMethod, Resource, ResourceMethod};
    use crate::CallFacts;

    #[test]
    fn a_row_names_its_part_and_its_method() {
        let mut seen = BTreeSet::new();
        for part in Part::ALL {
            assert_eq!(Part::named(part.name()), Some(part));
            assert!(!part.methods().is_empty(), "{part} has no method");
            for method in part.methods() {
                assert_eq!(method.part(), part);
                assert_eq!(method.entry(), format!("{part}.{}", method.name()));
                assert!(seen.insert(method.entry()), "{} is listed twice", method.entry());
                assert_eq!(PartMethod::of_entry(method.entry()), Some(method));
                assert_eq!(method.has_default(), method.body() != MethodBody::Required);
            }
        }
        assert_eq!(Part::of_entry("ibverbs.post_send"), None);
        assert_eq!(PartMethod::of_entry("fs.no_such_call"), None);
    }

    /// The catalogue and the traits agree: an entry with facts is a method of its part's trait.
    #[test]
    fn every_catalogue_entry_is_a_method() {
        let missing: Vec<_> = CallFacts::system_entries().filter(|entry| PartMethod::of_entry(entry).is_none()).collect();
        assert_eq!(missing, [""; 0], "catalogue entries that are no method of a part's trait");
    }

    /// The methods with no catalogue entry, each with the reason: one added to a trait is given
    /// facts, or is named here with what it does instead of a call a kernel is told of.
    #[test]
    fn the_methods_without_facts_are_known() {
        let without: Vec<_> = Part::ALL.iter().flat_map(|p| p.methods()).filter(|m| m.facts().is_none()).map(PartMethod::entry).collect();
        assert_eq!(without, UNCATALOGUED.iter().map(|(entry, _)| *entry).collect::<Vec<_>>());
        assert!(UNCATALOGUED.iter().all(|(_, reason)| !reason.is_empty()));
    }

    const UNCATALOGUED: &[(&str, &str)] = &[
        ("fs.reach", "answers a constant of the part's type: whether its storage reaches a real device"),
        ("fs.real_path", "answers where the part keeps a path's file, from the part's own state"),
        ("fs.reader", "builds a reader over an open file; each of its reads is told as `fs.read_at`"),
        ("fs.writer", "builds a writer over an open file; each of its writes is told as `fs.write_at`"),
        ("os.fork_guard", "builds a guard in the caller's memory; a fork is seen without a call"),
        ("net.now", "reads the clock the part reads its deadlines on: the reading is the clock's to tell"),
        (
            "loader.issuer",
            "answers the id on the loader's tokens, which the loader holds; the contract says it makes no call to the linker",
        ),
        ("threads.thread_of", "copies the thread's handle out of a join handle"),
        ("threads.current", "answers the calling thread's handle, which the thread already holds"),
        ("threads.spin_hint", "a processor hint inside a spin loop: a call told to a kernel there would be the loop's whole cost"),
        ("threads.idle_hint", "a hint inside a spin loop, as `threads.spin_hint` is"),
        ("threads.mutex", "builds a lock in the caller's memory; taking it is told as `threads.lock`"),
        (
            "threads.condvar",
            "builds a condition variable in the caller's memory; waiting on it is told as `threads.condvar_wait_by`",
        ),
        ("threads.barrier", "builds a barrier in the caller's memory; waiting at it is told as `threads.barrier_wait_by`"),
    ];

    /// The methods that take a deadline, read from the signatures, are the ones the names say:
    /// every `…_by`, and no other but the exceptions named here.
    #[test]
    fn a_method_that_takes_a_deadline_is_named_by() {
        /// Takes a deadline under another name.
        const OTHERWISE_NAMED: [(&str, &str); 2] = [
            ("clock.sleep_by_async", "the `async` form of `clock.sleep_by`: the suffix says how it waits"),
            ("scheduler.block", "the scheduler's own wait, which the `…_by` forms of a simulated world end in"),
        ];
        /// Named `…_by` and takes no deadline: none.
        const NAMED_ONLY: &[&str] = &[];
        let parts = Part::ALL.iter().flat_map(|p| p.methods()).map(|m| (m.entry(), m.name(), m.takes_deadline()));
        let resources = Resource::ALL.iter().flat_map(|r| r.methods()).map(|m| (m.entry(), m.name(), m.takes_deadline()));
        let (mut otherwise, mut named_only, mut timed) = (Vec::new(), Vec::new(), 0);
        for (entry, name, takes_deadline) in parts.chain(resources) {
            timed += usize::from(takes_deadline);
            match (takes_deadline, name.ends_with("_by")) {
                (true, false) => otherwise.push(entry),
                (false, true) => named_only.push(entry),
                _ => {}
            }
        }
        assert_eq!(otherwise, OTHERWISE_NAMED.map(|(entry, _)| entry), "the methods that take a deadline and are not named `…_by`");
        assert_eq!(named_only, NAMED_ONLY, "the methods named `…_by` that take no deadline");
        assert!(timed > 40, "{timed} methods take a deadline");
    }

    #[test]
    fn a_resources_row_names_its_resource_and_its_method() {
        let mut seen = BTreeSet::new();
        for resource in Resource::ALL {
            assert_eq!(Resource::named(resource.name()), Some(resource));
            assert_eq!(Part::named(resource.name()), None, "{resource} is also a part's name");
            assert!(!resource.methods().is_empty(), "{resource} has no method");
            for method in resource.methods() {
                assert_eq!(method.resource(), resource);
                assert_eq!(method.entry(), format!("{resource}.{}", method.name()));
                assert!(seen.insert(method.entry()), "{} is listed twice", method.entry());
                assert_eq!(ResourceMethod::of_entry(method.entry()), Some(method));
                assert_eq!(method.has_default(), method.body() != MethodBody::Required);
                assert_ne!(method.body(), MethodBody::Unsupported, "{}: no resource's method refuses by default", method.entry());
                assert_eq!(PartMethod::of_entry(method.entry()), None);
            }
        }
        assert_eq!(format!("{:?} {}", Resource::FORK_GUARD, Resource::FORK_GUARD), "Resource::FORK_GUARD fork_guard");
        assert_eq!(Resource::of_entry("fs.read"), None);
        assert_eq!(ResourceMethod::of_entry("mapping.no_such_method"), None);
        // The world's accessors are the parts', one each and in their order.
        let accessors: Vec<_> = Resource::WORLD.methods().iter().map(|m| m.name()).take(Part::ALL.len()).collect();
        assert_eq!(accessors, Part::ALL.map(Part::name));
    }
}
