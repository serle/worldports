//! A device register in a mapping, reached one whole access at a time.

use core::{fmt, marker::PhantomData, ptr::NonNull};

use crate::world::os::Mapping;

mod sealed {
    /// Closes [`RegisterWord`](super::RegisterWord) to the two widths a device bus carries whole.
    pub trait Sealed {}
    impl Sealed for u32 {}
    impl Sealed for u64 {}
}

/// A register's width: `u32` or `u64`.
pub trait RegisterWord: sealed::Sealed + Copy + fmt::Debug + Send + Sync + 'static {}
impl RegisterWord for u32 {}
impl RegisterWord for u64 {}

/// One register of a device, inside a mapping of its pages (a PCI BAR, an FPGA's region).
///
/// It is an aligned word that `Os::mmio_read32`, `mmio_write32` and their 64-bit forms access
/// whole, once per call, and that [`Watched`](crate::Watched) can name to a spin. It is made once,
/// where its offset is checked, and costs a pointer after that.
///
/// ```
/// use worldports::{Mapping, Os, Register};
///
/// /// Rings a queue's doorbell, then reads the device's status.
/// fn ring<O: Os>(os: &O, bar: &O::Mapping, tail: u32) -> Option<u32> {
///     // SAFETY: `bar` maps the device's register page, which nothing here makes a reference to.
///     let doorbell = unsafe { Register::<u32>::new(bar, 0x40) }?;
///     // SAFETY: as above.
///     let status = unsafe { Register::<u32>::new(bar, 0x44) }?;
///     os.mmio_write32(doorbell, tail);
///     Some(os.mmio_read32(status))
/// }
/// ```
pub struct Register<'a, T: RegisterWord> {
    at: NonNull<T>,
    map: PhantomData<&'a ()>,
}

impl<'a, T: RegisterWord> Register<'a, T> {
    /// Creates the register at `offset` of `map`; `None` when the word is not inside the run, or
    /// not aligned to its own width.
    ///
    /// # Safety
    ///
    /// For `'a`:
    /// - the word's page stays mapped, readable for a read and writable for a write, and is not
    ///   replaced;
    /// - no Rust reference points into the word, and no plain access of it overlaps one made
    ///   through this;
    /// - where the pages are ordinary memory and no device's (a file, a model), no two threads
    ///   access the word at once, one of them writing.
    ///
    /// What a written register makes the device do to memory is covered by the promise made where
    /// that memory was mapped for it (`Os::iommufd_map`, `Os::vfio_map_dma`).
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    #[must_use]
    pub unsafe fn new(map: &'a impl Mapping, offset: usize) -> Option<Self> {
        let end = offset.checked_add(size_of::<T>())?;
        let at = NonNull::new(map.as_ptr().wrapping_add(offset).cast::<T>())?;
        (end <= map.len() && at.is_aligned()).then_some(Self { at, map: PhantomData })
    }
    /// Returns a raw pointer to the register, for a part that makes the access.
    #[must_use]
    pub const fn as_ptr(self) -> *mut T {
        self.at.as_ptr()
    }
    /// Reads the register, one volatile access.
    #[expect(unsafe_code, reason = "the one volatile read the type exists for")]
    pub(crate) fn read(self) -> T {
        // SAFETY: `new`'s contract: an aligned word, mapped for `'a`, with no reference to it and
        // no access racing this one that the device does not itself order.
        unsafe { self.at.read_volatile() }
    }
    /// Writes the register, one volatile access.
    #[expect(unsafe_code, reason = "the one volatile write the type exists for")]
    pub(crate) fn write(self, value: T) {
        // SAFETY: as `read`, for a word `new`'s caller said is writable where it is written.
        unsafe { self.at.write_volatile(value) };
    }
}

impl<T: RegisterWord> Clone for Register<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: RegisterWord> Copy for Register<'_, T> {}

impl<T: RegisterWord> fmt::Debug for Register<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Register({:p})", self.at)
    }
}

// SAFETY: it is an address; `new`'s contract orders the accesses of two threads.
#[expect(unsafe_code, reason = "a raw pointer is not `Send`, and this one's accesses are ordered by its maker's promise")]
unsafe impl<T: RegisterWord> Send for Register<'_, T> {}
// SAFETY: as `Send`.
#[expect(unsafe_code, reason = "as `Send`")]
unsafe impl<T: RegisterWord> Sync for Register<'_, T> {}

#[cfg(test)]
#[expect(unsafe_code, reason = "the tests make registers of their own page")]
mod tests {
    use core::{cell::UnsafeCell, ops::Range};
    use std::boxed::Box;

    use super::Register;
    use crate::world::{Leak, Mapping, Watched};

    /// Sixteen bytes of a test's own.
    #[derive(Debug)]
    struct Words(Box<UnsafeCell<[u64; 2]>>);
    // SAFETY: each test uses its own from one thread.
    unsafe impl Sync for Words {}
    impl Leak for Words {}
    impl Mapping for Words {
        fn as_ptr(&self) -> *mut u8 {
            self.0.get().cast()
        }
        fn len(&self) -> usize {
            16
        }
        unsafe fn zero(&self, _: Range<usize>) {}
    }

    #[test]
    fn a_register_is_one_aligned_word_of_the_run() {
        let words = Words(Box::new(UnsafeCell::new([0; 2])));
        // SAFETY: `words` is this test's, touched by one thread through registers alone.
        let narrow = |offset| unsafe { Register::<u32>::new(&words, offset) };
        // SAFETY: as above.
        let wide = |offset| unsafe { Register::<u64>::new(&words, offset) };
        assert!(narrow(2).is_none() && narrow(16).is_none() && narrow(usize::MAX - 3).is_none() && wide(4).is_none() && wide(12).is_none());
        let (last, second) = (narrow(12).expect("the last word"), wide(8).expect("the second half"));
        second.write(u64::MAX);
        last.write(0);
        assert_eq!((last.read(), second.read()), (0, u64::from_ne_bytes([255, 255, 255, 255, 0, 0, 0, 0])));
        assert_eq!(Watched::from(second).load(), second.read());
    }
}
