//! The world's atomics: [`Word`], the integers an atomic holds, and [`AtomicWord`],
//! [`AtomicFlag`] and [`AtomicPointer`], std's method sets name for name, implemented here for
//! std's own atomics.

use core::{
    fmt::Debug,
    sync::atomic::{self, Ordering},
};

mod sealed {
    /// Closes [`Word`](super::Word) to the integers `core::sync::atomic` has an atomic for.
    pub trait Sealed {}
}

/// An integer an atomic holds: `u8` to `u64`, `i8` to `i64`, `usize` and `isize`.
pub trait Word: sealed::Sealed + Copy + Eq + Debug + Send + Sync + 'static {
    /// The matching `core::sync::atomic` type (`AtomicU64` for `u64`).
    type Std: AtomicWord<Self>;
}

/// An atomic integer of a world: std's method set, name for name, plus [`as_std`](Self::as_std).
///
/// Every world's atomic is `#[repr(transparent)]` over `V::Std`, so [`from_ptr`](Self::from_ptr)
/// can view a word another party laid out. On `Host` it *is* `V::Std`.
pub trait AtomicWord<V: Word>: Send + Sync + Default + Debug + 'static {
    /// Returns a new atomic holding `v`.
    fn new(v: V) -> Self;

    /// Views the word at `p` as this atomic, in place.
    ///
    /// This is how code generic over a world reads a word a device or a C library writes (a
    /// registered region, a library's global): on `Host` the view is the `core` atomic, and a
    /// simulated `Threads` schedules its accesses as it does any world atomic's.
    ///
    /// # Safety
    ///
    /// As `AtomicU64::from_ptr`: `p` is aligned to `align_of::<Self>()`, valid for reads and
    /// writes for `'a`, and every access to it for `'a` is atomic (no non-atomic access races
    /// with one through the view).
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn from_ptr<'a>(p: *mut V) -> &'a Self;

    /// Returns the value, through exclusive access.
    fn get_mut(&mut self) -> &mut V;
    /// Returns the value, consuming the atomic.
    fn into_inner(self) -> V;
    /// Returns the word as std's atomic, to hand to a kernel call (`futex_wait_by`, the spins).
    ///
    /// A load or store through it is no world call: no scheduling point, and no simulator sees
    /// it. A program stores to a world word through the world atomic.
    fn as_std(&self) -> &V::Std;

    /// Loads the value.
    fn load(&self, order: Ordering) -> V;
    /// Stores `v`.
    fn store(&self, v: V, order: Ordering);
    /// Stores `v`, and returns the previous value.
    fn swap(&self, v: V, order: Ordering) -> V;
    /// Stores `new` if the value is `current`: `Ok(previous)` if it did, `Err(actual)` if not.
    ///
    /// # Errors
    /// `Err(actual)` when the value was not `current`.
    fn compare_exchange(&self, current: V, new: V, success: Ordering, failure: Ordering) -> Result<V, V>;
    /// As [`compare_exchange`](Self::compare_exchange), but may fail when the value is `current`.
    ///
    /// # Errors
    /// `Err(actual)` when the exchange did not happen.
    fn compare_exchange_weak(&self, current: V, new: V, success: Ordering, failure: Ordering) -> Result<V, V>;
    /// Adds `v`, wrapping, and returns the previous value.
    fn fetch_add(&self, v: V, order: Ordering) -> V;
    /// Subtracts `v`, wrapping, and returns the previous value.
    fn fetch_sub(&self, v: V, order: Ordering) -> V;
    /// Bitwise `and` with `v`, and returns the previous value.
    fn fetch_and(&self, v: V, order: Ordering) -> V;
    /// Bitwise `nand` with `v`, and returns the previous value.
    fn fetch_nand(&self, v: V, order: Ordering) -> V;
    /// Bitwise `or` with `v`, and returns the previous value.
    fn fetch_or(&self, v: V, order: Ordering) -> V;
    /// Bitwise `xor` with `v`, and returns the previous value.
    fn fetch_xor(&self, v: V, order: Ordering) -> V;
    /// Stores the maximum of the value and `v`, and returns the previous value.
    fn fetch_max(&self, v: V, order: Ordering) -> V;
    /// Stores the minimum of the value and `v`, and returns the previous value.
    fn fetch_min(&self, v: V, order: Ordering) -> V;
    /// Applies `f` until its answer is stored: `Ok(previous)`, or `Err(previous)` once `f`
    /// answers `None`.
    ///
    /// # Errors
    /// `Err(previous)` when `f` answered `None`.
    fn try_update(&self, set: Ordering, fetch: Ordering, f: impl FnMut(V) -> Option<V>) -> Result<V, V>;
    /// Applies `f` until its answer is stored, and returns the previous value.
    fn update(&self, set: Ordering, fetch: Ordering, f: impl FnMut(V) -> V) -> V;
}

/// An atomic `bool` of a world: std's `AtomicBool` method set, name for name.
pub trait AtomicFlag: Send + Sync + Default + Debug + 'static {
    /// Returns a new atomic holding `v`.
    fn new(v: bool) -> Self;

    /// Views the byte at `p` as this atomic, in place.
    ///
    /// This is how code generic over a world reads a word a device or a C library writes (a
    /// registered region, a library's global): on `Host` the view is the `core` atomic, and a
    /// simulated `Threads` schedules its accesses as it does any world atomic's.
    ///
    /// # Safety
    ///
    /// As `AtomicBool::from_ptr`: `p` is valid for reads and writes for `'a`, holds `0` or `1`,
    /// and every access to it for `'a` is atomic.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn from_ptr<'a>(p: *mut bool) -> &'a Self;

    /// Returns the value, through exclusive access.
    fn get_mut(&mut self) -> &mut bool;
    /// Returns the value, consuming the atomic.
    fn into_inner(self) -> bool;
    /// Returns the flag as std's atomic, to hand to a kernel call.
    ///
    /// A load or store through it is no world call: no scheduling point, and no simulator sees
    /// it. A program stores to a world word through the world atomic.
    fn as_std(&self) -> &atomic::AtomicBool;

    /// Loads the value.
    fn load(&self, order: Ordering) -> bool;
    /// Stores `v`.
    fn store(&self, v: bool, order: Ordering);
    /// Stores `v`, and returns the previous value.
    fn swap(&self, v: bool, order: Ordering) -> bool;
    /// Stores `new` if the value is `current`.
    ///
    /// # Errors
    /// `Err(actual)` when the value was not `current`.
    fn compare_exchange(&self, current: bool, new: bool, success: Ordering, failure: Ordering) -> Result<bool, bool>;
    /// As [`compare_exchange`](Self::compare_exchange), but may fail when the value is `current`.
    ///
    /// # Errors
    /// `Err(actual)` when the exchange did not happen.
    fn compare_exchange_weak(&self, current: bool, new: bool, success: Ordering, failure: Ordering) -> Result<bool, bool>;
    /// Logical `and` with `v`, and returns the previous value.
    fn fetch_and(&self, v: bool, order: Ordering) -> bool;
    /// Logical `nand` with `v`, and returns the previous value.
    fn fetch_nand(&self, v: bool, order: Ordering) -> bool;
    /// Logical `or` with `v`, and returns the previous value.
    fn fetch_or(&self, v: bool, order: Ordering) -> bool;
    /// Logical `xor` with `v`, and returns the previous value.
    fn fetch_xor(&self, v: bool, order: Ordering) -> bool;
    /// Negates the value, and returns the previous value.
    fn fetch_not(&self, order: Ordering) -> bool;
    /// Applies `f` until its answer is stored.
    ///
    /// # Errors
    /// `Err(previous)` when `f` answered `None`.
    fn try_update(&self, set: Ordering, fetch: Ordering, f: impl FnMut(bool) -> Option<bool>) -> Result<bool, bool>;
    /// Applies `f` until its answer is stored, and returns the previous value.
    fn update(&self, set: Ordering, fetch: Ordering, f: impl FnMut(bool) -> bool) -> bool;
}

/// An atomic pointer of a world: std's `AtomicPtr` method set, name for name.
pub trait AtomicPointer<T: 'static>: Send + Sync + Default + Debug + 'static {
    /// Returns a new atomic holding `p`.
    fn new(p: *mut T) -> Self;

    /// Views the pointer at `p` as this atomic, in place.
    ///
    /// This is how code generic over a world reads a word a device or a C library writes (a
    /// registered region, a library's global): on `Host` the view is the `core` atomic, and a
    /// simulated `Threads` schedules its accesses as it does any world atomic's.
    ///
    /// # Safety
    ///
    /// As `AtomicPtr::from_ptr`: `p` is aligned to `align_of::<Self>()`, valid for reads and
    /// writes for `'a`, and every access to it for `'a` is atomic.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn from_ptr<'a>(p: *mut *mut T) -> &'a Self;

    /// Returns the pointer, through exclusive access.
    fn get_mut(&mut self) -> &mut *mut T;
    /// Returns the pointer, consuming the atomic.
    fn into_inner(self) -> *mut T;
    /// Returns the pointer as std's atomic, to hand to a kernel call.
    ///
    /// A load or store through it is no world call: no scheduling point, and no simulator sees
    /// it. A program stores to a world word through the world atomic.
    fn as_std(&self) -> &atomic::AtomicPtr<T>;

    /// Loads the pointer.
    fn load(&self, order: Ordering) -> *mut T;
    /// Stores `p`.
    fn store(&self, p: *mut T, order: Ordering);
    /// Stores `p`, and returns the previous pointer.
    fn swap(&self, p: *mut T, order: Ordering) -> *mut T;
    /// Stores `new` if the pointer is `current`.
    ///
    /// # Errors
    /// `Err(actual)` when the pointer was not `current`.
    fn compare_exchange(&self, current: *mut T, new: *mut T, success: Ordering, failure: Ordering) -> Result<*mut T, *mut T>;
    /// As [`compare_exchange`](Self::compare_exchange), but may fail when the pointer is `current`.
    ///
    /// # Errors
    /// `Err(actual)` when the exchange did not happen.
    fn compare_exchange_weak(&self, current: *mut T, new: *mut T, success: Ordering, failure: Ordering) -> Result<*mut T, *mut T>;
    /// Applies `f` until its answer is stored.
    ///
    /// # Errors
    /// `Err(previous)` when `f` answered `None`.
    fn try_update(&self, set: Ordering, fetch: Ordering, f: impl FnMut(*mut T) -> Option<*mut T>) -> Result<*mut T, *mut T>;
    /// Applies `f` until its answer is stored, and returns the previous value.
    fn update(&self, set: Ordering, fetch: Ordering, f: impl FnMut(*mut T) -> *mut T) -> *mut T;
}

/// Forwards each operation of the set to std's method of the same name.
macro_rules! forward {
    ($v:ty: $($op:ident),*) => {
        $(
            #[inline]
            fn $op(&self, v: $v, order: Ordering) -> $v {
                Self::$op(self, v, order)
            }
        )*
        #[inline]
        fn load(&self, order: Ordering) -> $v {
            Self::load(self, order)
        }
        #[inline]
        fn store(&self, v: $v, order: Ordering) {
            Self::store(self, v, order);
        }
        #[inline]
        fn compare_exchange(&self, current: $v, new: $v, success: Ordering, failure: Ordering) -> Result<$v, $v> {
            Self::compare_exchange(self, current, new, success, failure)
        }
        #[inline]
        fn compare_exchange_weak(&self, current: $v, new: $v, success: Ordering, failure: Ordering) -> Result<$v, $v> {
            Self::compare_exchange_weak(self, current, new, success, failure)
        }
        #[inline]
        fn try_update(&self, set: Ordering, fetch: Ordering, f: impl FnMut($v) -> Option<$v>) -> Result<$v, $v> {
            Self::try_update(self, set, fetch, f)
        }
        #[inline]
        fn update(&self, set: Ordering, fetch: Ordering, f: impl FnMut($v) -> $v) -> $v {
            Self::update(self, set, fetch, f)
        }
        #[inline]
        fn get_mut(&mut self) -> &mut $v {
            Self::get_mut(self)
        }
        #[inline]
        fn into_inner(self) -> $v {
            Self::into_inner(self)
        }
        #[inline]
        fn as_std(&self) -> &Self {
            self
        }
    };
}

/// Implements [`Word`] and [`AtomicWord`] for each integer and its std atomic.
macro_rules! words {
    ($($v:ty => $std:ident),* $(,)?) => {$(
        impl sealed::Sealed for $v {}
        impl Word for $v {
            type Std = atomic::$std;
        }
        impl AtomicWord<$v> for atomic::$std {
            #[inline]
            fn new(v: $v) -> Self {
                Self::new(v)
            }
            #[inline]
            #[expect(unsafe_code, reason = "std's own view, with the same `# Safety`")]
            unsafe fn from_ptr<'a>(p: *mut $v) -> &'a Self {
                // SAFETY: this fn's `# Safety` is std's `from_ptr`'s, which the caller upholds.
                unsafe { Self::from_ptr(p) }
            }
            forward!($v: swap, fetch_add, fetch_sub, fetch_and, fetch_nand, fetch_or, fetch_xor, fetch_max, fetch_min);
        }
    )*};
}

words! {
    u8 => AtomicU8, u16 => AtomicU16, u32 => AtomicU32, u64 => AtomicU64, usize => AtomicUsize,
    i8 => AtomicI8, i16 => AtomicI16, i32 => AtomicI32, i64 => AtomicI64, isize => AtomicIsize,
}

impl AtomicFlag for atomic::AtomicBool {
    #[inline]
    fn new(v: bool) -> Self {
        Self::new(v)
    }
    #[inline]
    #[expect(unsafe_code, reason = "std's own view, with the same `# Safety`")]
    unsafe fn from_ptr<'a>(p: *mut bool) -> &'a Self {
        // SAFETY: this fn's `# Safety` is std's `from_ptr`'s, which the caller upholds.
        unsafe { Self::from_ptr(p) }
    }
    #[inline]
    fn fetch_not(&self, order: Ordering) -> bool {
        Self::fetch_not(self, order)
    }
    forward!(bool: swap, fetch_and, fetch_nand, fetch_or, fetch_xor);
}

impl<T: 'static> AtomicPointer<T> for atomic::AtomicPtr<T> {
    #[inline]
    fn new(p: *mut T) -> Self {
        Self::new(p)
    }
    #[inline]
    #[expect(unsafe_code, reason = "std's own view, with the same `# Safety`")]
    unsafe fn from_ptr<'a>(p: *mut *mut T) -> &'a Self {
        // SAFETY: this fn's `# Safety` is std's `from_ptr`'s, which the caller upholds.
        unsafe { Self::from_ptr(p) }
    }
    forward!(*mut T: swap);
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering::SeqCst};

    use super::{AtomicFlag, AtomicPointer, AtomicWord, Word};

    /// Generic code over the traits reaches std's methods.
    fn bump<V: Word, A: AtomicWord<V>>(a: &A, by: V) -> V {
        a.fetch_add(by, SeqCst)
    }

    #[test]
    fn the_traits_are_stds_methods() {
        let a = <AtomicU64 as AtomicWord<u64>>::new(40);
        assert_eq!(bump(&a, 2), 40);
        assert_eq!(AtomicWord::load(&a, SeqCst), 42);
        assert_eq!(AtomicWord::compare_exchange(&a, 1, 2, SeqCst, SeqCst), Err(42));
        assert_eq!(AtomicWord::try_update(&a, SeqCst, SeqCst, |v| Some(v * 2)), Ok(42));
        assert_eq!(AtomicWord::into_inner(a), 84);
        let f = <AtomicBool as AtomicFlag>::new(false);
        assert!(!AtomicFlag::fetch_not(&f, SeqCst));
        assert!(AtomicFlag::load(f.as_std(), SeqCst));
        let mut x = 7_u32;
        let p = <AtomicPtr<u32> as AtomicPointer<u32>>::new(&raw mut x);
        assert_eq!(AtomicPointer::load(&p, SeqCst), &raw mut x);
    }

    /// A word in memory another party laid out is viewed in place.
    #[test]
    #[expect(unsafe_code, reason = "the view's own test")]
    fn from_ptr_views_a_word_in_place() {
        let mut word = 5_u32;
        // SAFETY: `word` is a live, aligned `u32` that only this view touches while it lives.
        let view: &AtomicU32 = unsafe { <AtomicU32 as AtomicWord<u32>>::from_ptr(&raw mut word) };
        AtomicWord::store(view, 9, SeqCst);
        assert_eq!(word, 9);
    }
}
