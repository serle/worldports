//! `Resource`: the contract's traits that are no part's, as data, and every method of each.

use core::fmt::{self, Write as _};

use super::{MethodBody, Part, resource_rows as rows};

/// One trait of the contract that a world answers and that is no part's.
///
/// It is the trait of something a part hands out (a mapping, a fork guard, an atomic, a
/// completion), or of what every such thing has (a descriptor to name it by, a way to keep it),
/// or `World` itself, which hands out the parts.
///
/// [`Part::methods`] lists what a world answers call by call; this lists the rest, so that a
/// tool can hold a world to every method of the contract and not only to its parts':
///
/// ```
/// use worldports::{MethodBody, Part, Resource};
///
/// assert_eq!(Resource::MAPPING.name(), "mapping");
/// assert_eq!(Resource::MAPPING.trait_name(), "Mapping");
/// assert_eq!(Resource::MAPPING.part(), Some(Part::OS));
/// let zero = Resource::MAPPING.method("zero").expect("a method of `Mapping`");
/// assert_eq!(zero.entry(), "mapping.zero");
/// assert_eq!(zero.body(), MethodBody::Required);
/// assert_eq!(Resource::of_entry("world.cached_by"), Some(Resource::WORLD));
/// ```
///
/// **What a lint in another crate does with it.** A simulator's lint that holds every method of
/// every part to an answer and a test does the same for these, from the same kind of row:
///
/// ```
/// use worldports::{Resource, ResourceMethod};
///
/// /// The resource methods a simulator's tests name.
/// const TESTED: &[&str] = &["fork_guard.is_forked", "mapping.len", "mapping.zero", "leak.leak"];
///
/// /// The methods of `resource` no test names.
/// fn untested(resource: Resource) -> impl Iterator<Item = &'static ResourceMethod> {
///     resource.methods().iter().filter(|m| !TESTED.contains(&m.entry()))
/// }
///
/// assert_eq!(untested(Resource::MAPPING).map(ResourceMethod::name).collect::<Vec<_>>(), ["as_ptr", "is_empty"]);
/// assert_eq!(untested(Resource::LEAK).count(), 0);
/// // A name the lint was given that is no method at all is a mistake in the lint's own list.
/// assert!(TESTED.iter().all(|entry| ResourceMethod::of_entry(entry).is_some()));
/// ```
///
/// The rows are generated from the traits' source, as the parts' are, and the same check fails
/// when a trait and its rows differ. Not listed, because no world writes them: the traits a
/// program or a library implements (`Port`, `Table`, `LibraryCall`, `WorkerMain`), the sealed
/// and the extension traits, the conformance suite's own, and the markers with no method
/// (`Fd`, `AsSocket`, `AsPidfd`, `Scheduled`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Resource(u8);

/// Each resource's name, its trait's name, the part that hands it out and its methods, in the
/// order of [`Resource::ALL`].
const RESOURCES: [(&str, &str, Option<Part>, &[ResourceMethod]); 19] = [
    ("world", "World", None, rows::WORLD),
    ("descriptors", "Descriptors", None, rows::DESCRIPTORS),
    ("descriptor", "AsDescriptor", None, rows::DESCRIPTOR),
    ("leak", "Leak", None, rows::LEAK),
    ("lend", "LendFd", None, rows::LEND),
    ("give", "IntoOwnedFd", None, rows::GIVE),
    ("mapping", "Mapping", Some(Part::OS), rows::MAPPING),
    ("fork_guard", "ForkGuard", Some(Part::OS), rows::FORK_GUARD),
    ("completion", "Completion", Some(Part::OS), rows::COMPLETION),
    ("region", "ShmRegion", Some(Part::SHM), rows::REGION),
    ("atomic", "AtomicWord", Some(Part::THREADS), rows::ATOMIC),
    ("atomic_bool", "AtomicFlag", Some(Part::THREADS), rows::ATOMIC_BOOL),
    ("atomic_ptr", "AtomicPointer", Some(Part::THREADS), rows::ATOMIC_PTR),
    ("scheduler", "Scheduler", Some(Part::THREADS), rows::SCHEDULER),
    ("xdp_umem", "XdpUmem", Some(Part::NET), rows::XDP_UMEM),
    ("xdp_rx", "XdpRx", Some(Part::NET), rows::XDP_RX),
    ("xdp_tx", "XdpTx", Some(Part::NET), rows::XDP_TX),
    ("endpoint", "Endpoint", None, rows::ENDPOINT),
    ("store", "Store", None, rows::STORE),
];

impl Resource {
    /// `World`: the parts' accessors, the endpoints and stores, the call and site hooks, the
    /// cells and the kernel check.
    pub const WORLD: Self = Self(0);
    /// `Descriptors`: what a part reads from a descriptor a C library handed out. Every part
    /// that names open resources in its calls has it.
    pub const DESCRIPTORS: Self = Self(1);
    /// `AsDescriptor`: what a part reads from a resource named in a call. Every resource that
    /// crosses to a part has it.
    pub const DESCRIPTOR: Self = Self(2);
    /// `Leak`: keeping a resource for the rest of the process. Every resource a part hands out
    /// to be dropped has it.
    pub const LEAK: Self = Self(3);
    /// `LendFd`: lending the real descriptor behind a resource to a call that borrows its
    /// number. A world's descriptors and files have it where they cross to a library.
    pub const LEND: Self = Self(4);
    /// `IntoOwnedFd`: giving a resource away as the real descriptor it holds. A world's
    /// descriptors and files have it where they cross to a library.
    pub const GIVE: Self = Self(5);
    /// `Mapping`: mapped memory, from `Os`.
    pub const MAPPING: Self = Self(6);
    /// `ForkGuard`: the mark of the process that made an object, from `Os::fork_guard`.
    pub const FORK_GUARD: Self = Self(7);
    /// `Completion`: one finished operation of a ring, from `Os::ring_next`.
    pub const COMPLETION: Self = Self(8);
    /// `ShmRegion`: a named shared-memory region, from `Shm`.
    pub const REGION: Self = Self(9);
    /// `AtomicWord`: an atomic integer, `Threads::Atomic`.
    pub const ATOMIC: Self = Self(10);
    /// `AtomicFlag`: an atomic `bool`, `Threads::AtomicBool`.
    pub const ATOMIC_BOOL: Self = Self(11);
    /// `AtomicPointer`: an atomic pointer, `Threads::AtomicPtr`.
    pub const ATOMIC_PTR: Self = Self(12);
    /// `Scheduler`: what a simulated `Threads` installs so that the contract's own waits and
    /// cells reach it.
    pub const SCHEDULER: Self = Self(13);
    /// `XdpUmem`: memory lent to the kernel for `AF_XDP` sockets, from `Net::xdp_umem`.
    pub const XDP_UMEM: Self = Self(14);
    /// `XdpRx`: the receive half of an `AF_XDP` socket, from `Net::xdp_bind`.
    pub const XDP_RX: Self = Self(15);
    /// `XdpTx`: the transmit half of an `AF_XDP` socket, from `Net::xdp_bind`.
    pub const XDP_TX: Self = Self(16);
    /// `Endpoint`: the world's client for one network service, from `World::endpoint`.
    pub const ENDPOINT: Self = Self(17);
    /// `Store`: the world's client for one data store, from `World::store`.
    pub const STORE: Self = Self(18);

    /// Every resource: the world, then what every resource has, then each part's.
    pub const ALL: [Self; 19] = [
        Self::WORLD,
        Self::DESCRIPTORS,
        Self::DESCRIPTOR,
        Self::LEAK,
        Self::LEND,
        Self::GIVE,
        Self::MAPPING,
        Self::FORK_GUARD,
        Self::COMPLETION,
        Self::REGION,
        Self::ATOMIC,
        Self::ATOMIC_BOOL,
        Self::ATOMIC_PTR,
        Self::SCHEDULER,
        Self::XDP_UMEM,
        Self::XDP_RX,
        Self::XDP_TX,
        Self::ENDPOINT,
        Self::STORE,
    ];

    /// Returns the resource's name: the word before the dot of its methods' entry names
    /// (`mapping`). Where a part's or the world's associated type carries the trait, it is that
    /// type's name (`Shm::Region`, `Threads::AtomicBool`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        RESOURCES[self.0 as usize].0
    }

    /// Returns the name of the resource's trait (`Mapping`).
    #[must_use]
    pub const fn trait_name(self) -> &'static str {
        RESOURCES[self.0 as usize].1
    }

    /// Returns the part that hands the resource out, or whose simulation installs it
    /// ([`SCHEDULER`](Self::SCHEDULER)); `None` for what belongs to no one part: the world, its
    /// endpoints and stores, and what every part's resources have.
    #[must_use]
    pub const fn part(self) -> Option<Part> {
        RESOURCES[self.0 as usize].2
    }

    /// Returns every method of the resource's trait, in the order the trait writes them.
    #[must_use]
    pub const fn methods(self) -> &'static [ResourceMethod] {
        RESOURCES[self.0 as usize].3
    }

    /// Returns the method `name` of the resource's trait (`"zero"`), or `None` if it has none.
    #[must_use]
    pub fn method(self, name: &str) -> Option<&'static ResourceMethod> {
        self.methods().iter().find(|m| m.name == name)
    }

    /// Returns the resource named `name` (`"mapping"`), or `None`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    /// Returns the resource whose name is the word before the dot of `entry` (`"mapping.len"`),
    /// whether or not its trait has such a method; `None` for any other entry (a part's, a
    /// library's).
    #[must_use]
    pub fn of_entry(entry: &str) -> Option<Self> {
        Self::named(entry.split_once('.')?.0)
    }
}

/// Writes the resource as its constant is named (`Resource::FORK_GUARD`).
impl fmt::Debug for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Resource::")?;
        self.name().chars().try_for_each(|c| f.write_char(c.to_ascii_uppercase()))
    }
}

/// Writes the resource's name (`fork_guard`).
impl fmt::Display for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One method of a resource's trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResourceMethod {
    resource: Resource,
    name: &'static str,
    entry: &'static str,
    body: MethodBody,
    deadline: bool,
}

impl ResourceMethod {
    /// Returns the row of `resource`'s method `name`; the generated rows write it.
    pub(super) const fn new(resource: Resource, name: &'static str, entry: &'static str, body: MethodBody) -> Self {
        Self {
            resource,
            name,
            entry,
            body,
            deadline: false,
        }
    }

    /// Returns the row marked as taking a deadline.
    pub(super) const fn with_deadline(mut self) -> Self {
        self.deadline = true;
        self
    }

    /// Returns the resource whose trait has the method.
    #[must_use]
    pub const fn resource(&self) -> Resource {
        self.resource
    }

    /// Returns the method's name in its trait (`zero`).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the method's entry name, `<resource>.<method>` (`mapping.zero`), in the form of a
    /// part's. It is a name for tools only: no site, no catalogue row and no breach uses it, and
    /// no kernel is told of a resource's method under it.
    #[must_use]
    pub const fn entry(&self) -> &'static str {
        self.entry
    }

    /// Returns what the trait gives the method when an implementation leaves it out: nothing,
    /// or a body that answers from the trait's other methods ([`MethodBody::Provided`]).
    #[must_use]
    pub const fn body(&self) -> MethodBody {
        self.body
    }

    /// Returns whether an implementation may leave the method out: false for a required one.
    #[must_use]
    pub const fn has_default(&self) -> bool {
        !matches!(self.body, MethodBody::Required)
    }

    /// Returns whether the method takes a deadline, as
    /// [`PartMethod::takes_deadline`](super::PartMethod::takes_deadline) does: `World::cached_by`
    /// and `Scheduler::block` do.
    #[must_use]
    pub const fn takes_deadline(&self) -> bool {
        self.deadline
    }

    /// Returns the method with the entry name `entry` (`"mapping.zero"`), or `None` if no
    /// resource's trait has it.
    #[must_use]
    pub fn of_entry(entry: &str) -> Option<&'static Self> {
        let (resource, name) = entry.split_once('.')?;
        Resource::named(resource)?.method(name)
    }
}
