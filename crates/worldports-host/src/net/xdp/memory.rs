//! A UMEM's memory: where it starts, and what keeps it mapped.

use core::ptr::NonNull;

use crate::{Kernel, LibcMapping};
use worldports::{Leak, Mapping};

/// A mapping the caller gave, of any world's type, kept until the UMEM is dropped or leaked.
///
/// One allocation at the registration, and a virtual call at the drop: the mapping's type is
/// the caller's, and the UMEM's type does not carry it.
pub(super) trait Lent: Send + Sync {
    /// Leaks the mapping, as [`Leak::leak`] on the value.
    fn leak_lent(self: Box<Self>);
}

impl<M: Mapping> Lent for M {
    #[track_caller]
    fn leak_lent(self: Box<Self>) {
        Leak::leak(*self);
    }
}

/// What keeps a UMEM's memory mapped.
pub(super) enum Keeper<K: Kernel> {
    /// The run `xdp_umem` mapped.
    Mapped(LibcMapping<K>),
    /// The mapping `xdp_umem_over` was given.
    Lent(Box<dyn Lent>),
    /// Nothing here: the caller of `xdp_umem_over_raw` keeps it mapped.
    Callers,
}

/// The registered memory of a UMEM.
pub(super) struct Memory<K: Kernel> {
    base: NonNull<u8>,
    keeper: Keeper<K>,
}

// SAFETY: `base` points into memory the keeper holds mapped (or the caller of
// `xdp_umem_over_raw` does), and this value gives out only the address: moving it to another
// thread moves the keeper, which is `Send`, with it.
unsafe impl<K: Kernel> Send for Memory<K> {}
// SAFETY: a shared reference gives out only the address; the keeper is `Sync`.
unsafe impl<K: Kernel> Sync for Memory<K> {}

impl<K: Kernel> Memory<K> {
    /// The memory starting at `base`, kept mapped by `keeper`.
    pub(super) const fn new(base: NonNull<u8>, keeper: Keeper<K>) -> Self {
        Self { base, keeper }
    }

    /// The first registered byte.
    #[inline]
    pub(super) const fn as_ptr(&self) -> *mut u8 {
        self.base.as_ptr()
    }

    /// Leaks what keeps the memory mapped: it stays mapped for the life of the process.
    #[track_caller]
    pub(super) fn leak(self) {
        match self.keeper {
            Keeper::Mapped(map) => map.leak(),
            Keeper::Lent(map) => map.leak_lent(),
            Keeper::Callers => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use core::{
        ops::Range,
        ptr::NonNull,
        sync::atomic::{AtomicU32, Ordering::Relaxed},
    };

    use super::{Keeper, Memory};
    use crate::Linux;
    use worldports::{Leak, Mapping};

    static DROPPED: AtomicU32 = AtomicU32::new(0);
    static LEAKED: AtomicU32 = AtomicU32::new(0);

    /// A mapping of another world: eight bytes of a static, counting its drops and leaks.
    #[derive(Debug)]
    struct Elsewhere(NonNull<u8>);
    // SAFETY: the pointer is to a static that nothing reads or writes.
    unsafe impl Send for Elsewhere {}
    // SAFETY: as `Send`.
    unsafe impl Sync for Elsewhere {}
    impl Drop for Elsewhere {
        fn drop(&mut self) {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
    impl Leak for Elsewhere {
        fn leak(self) {
            LEAKED.fetch_add(1, Relaxed);
            core::mem::forget(self);
        }
    }
    impl Mapping for Elsewhere {
        unsafe fn zero(&self, _range: Range<usize>) {}
        fn as_ptr(&self) -> *mut u8 {
            self.0.as_ptr()
        }
        fn len(&self) -> usize {
            8
        }
    }

    /// A lent mapping lives as long as the memory, is dropped once with it, and is leaked, not
    /// dropped, when the memory is; memory the caller keeps mapped drops nothing.
    #[test]
    fn the_memory_keeps_what_it_was_lent_and_gives_it_up_once() {
        static BYTES: [u8; 8] = [0; 8];
        let base = NonNull::from(&BYTES).cast::<u8>();
        let lent = Memory::<Linux>::new(base, Keeper::Lent(Box::new(Elsewhere(base))));
        assert_eq!((lent.as_ptr(), DROPPED.load(Relaxed)), (base.as_ptr(), 0));
        drop(lent);
        assert_eq!((DROPPED.load(Relaxed), LEAKED.load(Relaxed)), (1, 0));
        Memory::<Linux>::new(base, Keeper::Lent(Box::new(Elsewhere(base)))).leak();
        assert_eq!((DROPPED.load(Relaxed), LEAKED.load(Relaxed)), (1, 1));
        let callers = Memory::<Linux>::new(base, Keeper::Callers);
        assert_eq!(callers.as_ptr(), base.as_ptr());
        callers.leak();
        assert_eq!((DROPPED.load(Relaxed), LEAKED.load(Relaxed)), (1, 1));
    }
}
