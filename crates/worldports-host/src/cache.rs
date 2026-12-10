//! `Cache`: where a composed world keeps the values a library caches per world
//! (`World::cached`), its own or the process's.
//!
//! Design: .notes/design/WORLDPORTS.md §04

use core::{
    any::Any,
    fmt,
    hash::{Hash, Hasher},
    ptr,
};
use std::{boxed::Box, sync::OnceLock};

use crate::kept::Kept;

/// Where a [`Parts`](crate::Parts) world keeps the values a library caches with
/// [`World::cached`](worldports::World::cached): its own, which `parts!` gives every world it
/// writes, or the process's, which [`Host`](struct@crate::Host) uses.
///
/// A composed world usually replaces a part of `Host`'s, and a library's cached value was
/// computed through that part: a symbol bound through a test's loader is a token of that loader,
/// and handed to `Host`'s loader it is refused. So each world `parts!` writes keeps its own
/// values, and a copy of the world, which is the same world, shares them.
///
/// ```
/// use std::sync::OnceLock;
///
/// use worldports::World;
/// use worldports_host::{Cache, Host, parts};
///
/// static BOOT: OnceLock<u32> = OnceLock::new();
/// let composed = parts! {};
/// assert_eq!(*composed.cached(&BOOT, || 1), 1);
/// assert_eq!(*Host.cached(&BOOT, || 2), 2); // `Host`'s is the process's
/// assert_eq!(*composed.cached(&BOOT, || 3), 1); // the composed world keeps its own
/// let shared = parts! { cache: Cache::PROCESS };
/// assert_eq!(*shared.cached(&BOOT, || 4), 2); // unless told to share the process's
/// ```
///
/// **The contract it keeps.** `init` runs once per world and static, outside any lock of the
/// cache's (each value has its own `OnceLock`, as the process's static is one), so it may call
/// `cached` for another static. Each world's values are a list of its own, read and added to
/// without a lock, so a forked child finds its parent's values, and a lookup walks only that
/// world's values, however many worlds the process has made. A value is kept for the rest of
/// the process, as `&'static T` requires, even once no world holds its cache: a world costs its
/// list's 16 bytes and its values for good. `Host`'s lookup is the static's own.
#[derive(Clone, Copy)]
pub struct Cache {
    cells: Option<&'static Kept<Cell>>,
}

/// One value of one static in one world: the static's address, and the value's own cell.
struct Cell {
    process: usize,
    value: Box<dyn Any + Send + Sync>,
}

/// Every world's list, kept for the rest of the process (so a forked child and a leak checker
/// find each one).
static WORLDS: Kept<Kept<Cell>> = Kept::new();

impl Cache {
    /// The process's values: a world with this cache shares every cached value with `Host`.
    pub const PROCESS: Self = Self { cells: None };

    /// Returns a cache of a world's own, shared with no other world.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cells: Some(WORLDS.push(Kept::new())),
        }
    }

    /// Returns this cache's value of `process`, made with `init` on the first call: `World::cached`
    /// of a world that keeps it.
    pub fn cached<T: Send + Sync + 'static>(&self, process: &'static OnceLock<T>, init: impl FnOnce() -> T) -> &'static T {
        let Some(cells) = self.cells else {
            return process.get_or_init(init);
        };
        let key = ptr::from_ref(process).addr();
        let cell = cells.find_or_add(
            |c| c.process == key,
            || Cell {
                process: key,
                value: Box::new(OnceLock::<T>::new()),
            },
        );
        let value: &'static OnceLock<T> = cell.value.downcast_ref().unwrap_or_else(|| unreachable!("a static's cell holds the static's own type"));
        value.get_or_init(init)
    }
}

impl Default for Cache {
    /// Returns a cache of a world's own: [`Cache::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// Two caches are equal when they are the same world's (or both the process's).
impl PartialEq for Cache {
    fn eq(&self, other: &Self) -> bool {
        match (self.cells, other.cells) {
            (Some(a), Some(b)) => ptr::eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}
impl Eq for Cache {}
impl Hash for Cache {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.cells.map(|c| ptr::from_ref(c).addr()).hash(state);
    }
}

impl fmt::Debug for Cache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.cells {
            Some(cells) => write!(f, "Cache(world {:#x})", ptr::from_ref(cells).addr()),
            None => f.write_str("Cache::PROCESS"),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::{
        cell::Cell,
        hash::{Hash, Hasher},
    };
    use std::{hash::DefaultHasher, sync::OnceLock, thread};

    use super::Cache;

    /// Each world's cache keeps its own value of a static, a copy shares it, and the process's
    /// is the static's.
    #[test]
    fn each_world_keeps_its_own_value() {
        static FACT: OnceLock<u32> = OnceLock::new();
        let (a, b) = (Cache::new(), Cache::new());
        assert_eq!(*a.cached(&FACT, || 1), 1);
        assert_eq!(*b.cached(&FACT, || 2), 2);
        let copy = a;
        assert_eq!(*copy.cached(&FACT, || 3), 1);
        assert_eq!(*Cache::PROCESS.cached(&FACT, || 4), 4);
        assert_eq!(FACT.get(), Some(&4));
    }

    /// `init` may read another static through the same cache: no lock of the cache's is held.
    #[test]
    fn init_reads_another_static() {
        static INNER: OnceLock<u32> = OnceLock::new();
        static OUTER: OnceLock<u32> = OnceLock::new();
        let c = Cache::new();
        assert_eq!(*c.cached(&OUTER, || c.cached(&INNER, || 5) + 1), 6);
    }

    /// Equal caches hash alike: a copy is the same world, and the process's is one.
    #[test]
    fn a_copy_is_the_same_world() {
        let hash = |c: Cache| {
            let mut h = DefaultHasher::new();
            c.hash(&mut h);
            h.finish()
        };
        let a = Cache::new();
        let copy = a;
        assert_eq!((a, hash(a)), (copy, hash(copy)));
        assert_ne!(hash(a), hash(Cache::new()));
        assert_ne!(hash(a), hash(Cache::PROCESS));
        assert_ne!(a, Cache::PROCESS);
    }

    /// A lookup walks only its own world's values: as many as it has cached, however many other
    /// worlds have cached values since.
    #[test]
    fn a_lookup_walks_only_its_own_worlds_values() {
        static A: OnceLock<u32> = OnceLock::new();
        static B: OnceLock<u32> = OnceLock::new();
        let mine = Cache::new();
        let _ = (mine.cached(&A, || 1), mine.cached(&B, || 2));
        let others = if cfg!(miri) { 20 } else { 2_000 };
        for i in 0..others {
            let w = Cache::new();
            let _ = (w.cached(&A, || i), w.cached(&B, || i));
        }
        let walked = Cell::new(0);
        let cells = mine.cells.expect("a world's own cache");
        assert!(
            cells
                .find(|_| {
                    walked.set(walked.get() + 1);
                    false
                })
                .is_none()
        );
        assert_eq!(walked.get(), 2);
        assert_eq!((*mine.cached(&A, || 9), *mine.cached(&B, || 9)), (1, 2));
    }

    /// Threads racing for one world's first value agree on it, and `init` runs once.
    #[test]
    fn racing_threads_agree() {
        static FACT: OnceLock<usize> = OnceLock::new();
        let c = Cache::new();
        let seen: Vec<usize> = thread::scope(|s| {
            let hs: Vec<_> = (0..3).map(|i| s.spawn(move || *c.cached(&FACT, || i))).collect();
            hs.into_iter().map(|h| h.join().expect("a caching thread")).collect()
        });
        assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    }
}
