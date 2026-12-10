//! `Kept<T>`: a set that only grows, read and added to without a lock, so a forked child finds
//! it whole whatever another thread of the parent was doing at the fork.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
use std::boxed::Box;

/// One value of a [`Kept`] set, and the values added before it.
struct Node<T: 'static> {
    value: T,
    older: Option<&'static Node<T>>,
}

/// A set of values kept for the rest of the process: a list each addition pushes a node onto
/// with one compare-and-swap, and a reader walks from its head. No value is ever removed, so a
/// node, once reachable, stays valid; and with no lock, a child forked while another thread was
/// adding finds either the list with that node or the list without it.
///
/// Each lookup walks the list, so it suits a set of tens of values read off the hot path: the
/// libraries and object names of one process.
pub(crate) struct Kept<T: 'static> {
    head: AtomicPtr<Node<T>>,
    /// Shared between threads only as `&T`: `Sync` when `T` is.
    values: PhantomData<T>,
}

impl<T: 'static> Kept<T> {
    /// Returns an empty set.
    pub(crate) const fn new() -> Self {
        Self {
            head: AtomicPtr::new(ptr::null_mut()),
            values: PhantomData,
        }
    }

    /// The newest node, or `None` for an empty set.
    fn newest(&self) -> Option<&'static Node<T>> {
        // Acquire: pairs with the `Release` of the push that published the node, so its value and
        // its link are seen whole.
        let p = self.head.load(Ordering::Acquire);
        // SAFETY: the head is null or a node `find_or_add` or `push` published whole by its `Release`
        // compare-and-swap; nodes are never freed, so it is valid for `'static`.
        unsafe { p.as_ref() }
    }

    /// Returns the first value, newest first, that `found` accepts.
    pub(crate) fn find(&self, found: impl Fn(&T) -> bool) -> Option<&'static T> {
        Self::find_from(self.newest(), None, &found)
    }

    /// The first value `found` accepts in the nodes from `from` down to (not including) `until`.
    fn find_from(mut from: Option<&'static Node<T>>, until: Option<&'static Node<T>>, found: &impl Fn(&T) -> bool) -> Option<&'static T> {
        while let Some(node) = from {
            if until.is_some_and(|u| ptr::eq(u, node)) {
                return None;
            }
            if found(&node.value) {
                return Some(&node.value);
            }
            from = node.older;
        }
        None
    }

    /// Adds `value` whatever the set holds, without looking for it, and returns it.
    pub(crate) fn push(&self, value: T) -> &'static T {
        let node = Box::into_raw(Box::new(Node { value, older: self.newest() }));
        loop {
            // SAFETY: the node is not yet published, so it is this thread's alone.
            let older = unsafe { (*node).older };
            let expected = older.map_or(ptr::null_mut(), |n| ptr::from_ref(n).cast_mut());
            // Release: publishes the node's value and link to the readers' `Acquire`.
            match self.head.compare_exchange(expected, node, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    // SAFETY: the node is published and never freed: valid for `'static`.
                    let node: &'static Node<T> = unsafe { &*node };
                    return &node.value;
                }
                Err(now) => {
                    // SAFETY: as in `newest`: a node published whole and never freed.
                    let now = unsafe { now.as_ref() };
                    // SAFETY: still unpublished, still this thread's alone.
                    unsafe { (*node).older = now };
                }
            }
        }
    }

    /// Returns the value `found` accepts, adding `make()` when none does. Two threads that add
    /// the same value at once agree on one: the loser of the race frees its node and finds the winner's.
    pub(crate) fn find_or_add(&self, found: impl Fn(&T) -> bool, make: impl FnOnce() -> T) -> &'static T {
        let mut seen = self.newest();
        if let Some(v) = Self::find_from(seen, None, &found) {
            return v;
        }
        let node = Box::into_raw(Box::new(Node { value: make(), older: seen }));
        loop {
            let expected = seen.map_or(ptr::null_mut(), |n| ptr::from_ref(n).cast_mut());
            // Release: publishes the node's value and link to the readers' `Acquire`. Acquire on
            // failure: the newer nodes read below are seen whole.
            match self.head.compare_exchange(expected, node, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    // SAFETY: the node is published and never freed: valid for `'static`.
                    let node: &'static Node<T> = unsafe { &*node };
                    return &node.value;
                }
                Err(now) => {
                    // SAFETY: as in `newest`: a node published whole and never freed.
                    let now = unsafe { now.as_ref() };
                    if let Some(v) = Self::find_from(now, seen, &found) {
                        // SAFETY: another thread added the value first; this node was never
                        // published, so no other thread can reach it, and it is freed once.
                        drop(unsafe { Box::from_raw(node) });
                        return v;
                    }
                    seen = now;
                    // SAFETY: the node is still this thread's alone (unpublished).
                    unsafe { (*node).older = seen };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::{cell::Cell, ptr};
    use std::{sync::Barrier, thread, vec::Vec};

    use super::Kept;

    /// A value is found once added, and adding it again finds the first copy.
    #[test]
    fn a_value_is_kept_once() {
        static SET: Kept<u32> = Kept::new();
        assert_eq!(SET.find(|v| *v == 7), None);
        let first = SET.find_or_add(|v| *v == 7, || 7);
        let again = SET.find_or_add(|v| *v == 7, || unreachable!("7 is kept"));
        assert!(ptr::eq(first, again));
        assert_eq!(SET.find(|v| *v == 7), Some(&7));
    }

    /// Values pushed from racing threads are all kept, each once.
    #[test]
    fn racing_pushes_keep_every_value() {
        static SET: Kept<u32> = Kept::new();
        thread::scope(|s| {
            for t in 0..3_u32 {
                s.spawn(move || (0..4).for_each(|v| _ = SET.push(t * 10 + v)));
            }
        });
        for v in (0..3).flat_map(|t| (0..4).map(move |v| t * 10 + v)) {
            assert_eq!(SET.find(|k| *k == v), Some(&v));
        }
        let n = Cell::new(0);
        assert_eq!(
            SET.find(|_| {
                n.set(n.get() + 1);
                false
            }),
            None
        );
        assert_eq!(n.get(), 12);
    }

    /// Threads adding the same values at once agree on one copy of each.
    #[test]
    fn racing_additions_agree_on_one_copy() {
        static SET: Kept<u32> = Kept::new();
        let threads = if cfg!(miri) { 3 } else { 8 };
        let start = Barrier::new(threads);
        let found: Vec<Vec<usize>> = thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        (0..4_u32).map(|v| ptr::from_ref(SET.find_or_add(|k| *k == v, || v)).addr()).collect()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("an adding thread")).collect()
        });
        assert!(found.windows(2).all(|w| w[0] == w[1]), "{found:?}");
    }
}
