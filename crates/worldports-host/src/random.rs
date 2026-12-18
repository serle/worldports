//! `Host`'s randomness: `getrandom(2)` over a `Kernel`.

use core::{fmt, mem, ptr};
use std::io;

use crate::{Kernel, Linux, TypedCall, kernel::Entered};
use worldports::{GetrandomFlags, Random, RandomStream, SystemCall, random_calls};

/// [`Host`](struct@crate::Host)'s randomness: [`Random::fill`] is the kernel's `getrandom`, never
/// waiting; the streams are seeded from it. Zero-sized over [`Linux`].
///
/// ```
/// use worldports::prelude::*;
/// use worldports_host::LibcRandom;
///
/// let mut a = [0; 32];
/// let mut b = [0; 32];
/// LibcRandom.fill(&mut a)?;
/// LibcRandom.fill(&mut b)?;
/// assert_ne!(a, b);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct LibcRandom<K: Kernel = Linux> {
    kernel: K,
}

/// [`LibcRandom`](struct@LibcRandom) over [`Linux`], as a value: `random: LibcRandom`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `random: LibcRandom`")]
pub const LibcRandom: LibcRandom = LibcRandom { kernel: Linux };

const _: () = assert!(size_of::<LibcRandom>() == 0, "`LibcRandom` is zero-sized over Linux");

impl<K: Kernel> LibcRandom<K> {
    /// Returns the randomness over `kernel`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(kernel: K) -> Self {
        Self { kernel }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }

    /// Lends `kernel` as the randomness over it, for as long as the kernel lives.
    #[inline]
    pub(crate) const fn lend(kernel: &K) -> &Self {
        // SAFETY: `LibcRandom<K>` is `#[repr(transparent)]` over its one field, a `K`, so a valid,
        // aligned reference to a `K` is one to a `LibcRandom<K>`, for the same lifetime.
        unsafe { &*ptr::from_ref(kernel).cast::<Self>() }
    }

    /// Makes typed call `M`, which fills `buf`, between the kernel's `enter` and `leave`.
    #[inline]
    #[track_caller]
    fn filled<M: SystemCall>(&self, buf: &mut [u8]) -> io::Result<()> {
        let room = buf.len();
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, "{room} bytes");
        let info = TypedCall::system::<M>(&detail);
        self.kernel.enter(&info)?;
        let entered = Entered::new(&self.kernel, &info);
        let answer = self.fill_body(buf);
        entered.leave(answer.as_ref().map(drop));
        answer
    }

    /// Fills `buf` with `getrandom(GRND_NONBLOCK)`, again after a short count or `EINTR`.
    fn fill_body(&self, buf: &mut [u8]) -> io::Result<()> {
        let mut rest = buf;
        while !rest.is_empty() {
            let room = rest.len();
            match self.kernel.getrandom(rest, GetrandomFlags::NONBLOCK) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                Ok(n) => {
                    assert!(
                        n <= room,
                        "Kernel::getrandom answered {n} for a buffer of {room}: a kernel's count never exceeds the buffer it was given"
                    );
                    rest = &mut mem::take(&mut rest)[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl<K: Kernel> fmt::Debug for LibcRandom<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LibcRandom")
    }
}

impl<K: Kernel> Random for LibcRandom<K> {
    #[inline]
    #[track_caller]
    fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
        self.filled::<random_calls::Fill>(buf)
    }
    #[inline]
    #[track_caller]
    fn next_u64(&self) -> io::Result<u64> {
        let mut bytes = [0; 8];
        self.filled::<random_calls::NextU64>(&mut bytes)?;
        Ok(u64::from_ne_bytes(bytes))
    }
    #[inline]
    #[track_caller]
    fn stream(&self, _: u64) -> io::Result<RandomStream> {
        let mut seed = [0; 32];
        self.filled::<random_calls::Stream>(&mut seed)?;
        Ok(RandomStream::from_seed(seed))
    }
}
