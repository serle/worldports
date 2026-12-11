//! A world's own cells: one slot per cell, keyed by the cell's address, in 256 lock-free bucket
//! lists made at the world's first use and kept for the rest of the process.

use core::{
    any::{self, TypeId},
    array, ptr,
    sync::atomic::{
        AtomicPtr,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use std::boxed::Box;

#[cfg(all(test, worldports_loom))]
use loom::{cell::UnsafeCell as LoomCell, sync::atomic::AtomicPtr as LoomPtr};

use super::slot::Slot;

/// How many bucket lists a world's store has.
const BUCKETS: usize = 256;

/// A bucket's head or an entry's next pointer: loom's atomic under the loom models, which check
/// the orderings that publish an entry and the buckets.
#[cfg(not(all(test, worldports_loom)))]
type Link<T> = AtomicPtr<T>;
#[cfg(all(test, worldports_loom))]
type Link<T> = LoomPtr<T>;

/// Every store made, newest first: a store is never freed, and this list keeps it, its buckets
/// and every value in it reachable, so a leak checker (Miri, the leak sanitizer) reports none of them.
static STORES: AtomicPtr<Store> = AtomicPtr::new(ptr::null_mut());

/// A world's slots.
#[derive(Debug)]
pub(crate) struct Store {
    buckets: Link<Buckets>,
    /// The store made before this one, on [`STORES`].
    older: AtomicPtr<Store>,
}

/// The heads of the bucket lists, each a list of [`Entry`]s, newest first: written before the
/// buckets are published.
struct Buckets(Published<[Link<Entry>; BUCKETS]>);

/// One cell's slot in one world.
struct Entry {
    /// Which cell, and its type: written before the entry is published.
    id: Published<Id>,
    slot: Slot,
    next: Link<Entry>,
}

/// The cell an entry is for.
struct Id {
    /// The cell's address.
    key: usize,
    /// The type of the cell's value, which every look checks.
    value_type: TypeId,
    value_name: &'static str,
}

/// A value written once, before the struct holding it is published, and only read after: plain
/// memory, and under the loom models a cell whose reads loom checks are ordered after the write.
#[cfg(not(all(test, worldports_loom)))]
struct Published<T>(T);

#[cfg(not(all(test, worldports_loom)))]
impl<T> Published<T> {
    const fn new(v: T) -> Self {
        Self(v)
    }
    const fn get(&self) -> &T {
        &self.0
    }
}

#[cfg(all(test, worldports_loom))]
struct Published<T>(LoomCell<T>);

#[cfg(all(test, worldports_loom))]
impl<T> Published<T> {
    fn new(v: T) -> Self {
        Self(LoomCell::new(v))
    }
    #[expect(unsafe_code, reason = "a read of a value never written after its publication")]
    fn get(&self) -> &T {
        // SAFETY: the value is written only by `new`, so a shared reference to it never aliases
        // a write.
        self.0.with(|p| unsafe { &*p })
    }
}

impl Store {
    /// Returns a store with no buckets yet.
    pub(crate) fn new() -> Self {
        Self {
            buckets: Link::new(ptr::null_mut()),
            older: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Returns a new store, kept for the rest of the process on [`STORES`].
    pub(crate) fn kept() -> &'static Self {
        let store: &'static Self = Box::leak(Box::new(Self::new()));
        // Relaxed: the list is never walked; it only holds the pointers.
        let mut newest = STORES.load(Relaxed);
        loop {
            store.older.store(newest, Relaxed);
            match STORES.compare_exchange_weak(newest, ptr::from_ref(store).cast_mut(), Relaxed, Relaxed) {
                Ok(_) => return store,
                Err(now) => newest = now,
            }
        }
    }

    /// Returns this world's slot for the cell at `key`, whose value is a `T`, adding it at the
    /// first look.
    ///
    /// # Panics
    ///
    /// When the slot at `key` was made for another type: a cell's address names one type.
    #[expect(unsafe_code, reason = "a walk of a bucket list, and the entry this call makes for it")]
    pub(crate) fn slot<T: 'static>(&'static self, key: usize) -> &'static Slot {
        let head = &self.buckets().0.get()[bucket(key)];
        let mut first = head.load(Acquire);
        let mut made: *mut Entry = ptr::null_mut();
        loop {
            // SAFETY: `first` is the head loaded (`Acquire`) from this world's bucket.
            if let Some(found) = unsafe { find(first, key) } {
                if !made.is_null() {
                    // SAFETY: `made` is this call's own box, which lost the exchange to another
                    // thread's entry for the same key: never published, so no other thread has it.
                    drop(unsafe { Box::from_raw(made) });
                }
                let id = found.id.get();
                assert!(
                    id.value_type == TypeId::of::<T>(),
                    "a cell's slot holds `{}`, and was asked for `{}`",
                    id.value_name,
                    any::type_name::<T>()
                );
                return &found.slot;
            }
            if made.is_null() {
                made = Box::into_raw(Box::new(Entry {
                    id: Published::new(Id {
                        key,
                        value_type: TypeId::of::<T>(),
                        value_name: any::type_name::<T>(),
                    }),
                    slot: Slot::new(),
                    next: Link::new(ptr::null_mut()),
                }));
            }
            // SAFETY: `made` is this call's own box, not yet published.
            let entry: &Entry = unsafe { &*made };
            entry.next.store(first, Relaxed);
            match head.compare_exchange(first, made, Release, Acquire) {
                // SAFETY: published now, and never freed: a leaked `Entry`.
                Ok(_) => return unsafe { &(*made).slot },
                Err(now) => first = now,
            }
        }
    }

    /// Returns the buckets, making them at the first call.
    #[expect(unsafe_code, reason = "a pointer to leaked buckets, published once")]
    fn buckets(&self) -> &'static Buckets {
        let now = self.buckets.load(Acquire);
        if !now.is_null() {
            // SAFETY: a non-null pointer here is a leaked `Buckets`, published by the `Release`
            // exchange below, which this `Acquire` load pairs with; it is never freed.
            return unsafe { &*now };
        }
        let made = Box::into_raw(Box::new(Buckets(Published::new(array::from_fn(|_| Link::new(ptr::null_mut()))))));
        match self.buckets.compare_exchange(ptr::null_mut(), made, Release, Acquire) {
            // SAFETY: `made` is the box just leaked, now published and never freed.
            Ok(_) => unsafe { &*made },
            Err(first) => {
                // SAFETY: `made` lost the exchange, so no other thread has seen it: it is still
                // this call's own box.
                drop(unsafe { Box::from_raw(made) });
                // SAFETY: `first` is the published buckets, as above.
                unsafe { &*first }
            }
        }
    }
}

/// Returns the entry for `key` on the list from `first`.
///
/// # Safety
///
/// `first` is null or a bucket's head, loaded by an `Acquire` load.
#[expect(unsafe_code, reason = "a walk of a list of leaked entries")]
unsafe fn find(first: *mut Entry, key: usize) -> Option<&'static Entry> {
    let mut at = first;
    while !at.is_null() {
        // SAFETY: the caller's promise, and every pointer on a list is a leaked `Entry`, published
        // by a `Release` exchange on the head that the `Acquire` load pairs with (its `next` was
        // written before that exchange); entries are never freed.
        let entry: &'static Entry = unsafe { &*at };
        if entry.id.get().key == key {
            return Some(entry);
        }
        at = entry.next.load(Relaxed);
    }
    None
}

/// Returns the bucket of the cell at `key`: its address's bits above the alignment of a cell.
const fn bucket(key: usize) -> usize {
    ((key >> 3) ^ (key >> 11)) % BUCKETS
}
