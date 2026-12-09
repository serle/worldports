//! `Host`, the production world: zero-sized, its parts thin calls over `std`.
//!
//! Design: .notes/design/WORLDPORTS.md §04, §07

use core::{any, fmt, hash, marker::PhantomData};

use super::{StdEnv, StdFs, World};
use crate::{KernelTooOld, KernelVersion, ProcessClock, SystemClock, kernel};

/// The production world: the real clock, files and environment. Zero-sized.
///
/// Most of its calls are the `std` call itself, inlined: `read`, `read_to_string`, `write`,
/// `create_dir_all`, `remove_file`, `rename`, `var_os`, `vars`, `temp_dir`, `now` and
/// `block_until`. For those, a program generic over `W: World` compiles on `Host` to the code it
/// would have been without the parameter: `w.fs().read(p)` is `std::fs::read(p)`. These differ:
///
/// - `read_dir` reads the whole listing into a `Vec` up front, asks each entry for its type, and
///   fails on the first entry it cannot read;
/// - `metadata` returns worldports' [`Metadata`](crate::Metadata), not `std::fs::Metadata`;
/// - `env().var` returns `None` for a value that is not UTF-8;
/// - `clock().spawn(..).join()` resumes the thread's panic instead of returning a `Result`;
/// - [`SystemClock`]'s async `sleep_until` is served by a timer thread of worldports' own;
/// - in debug builds, the first `fs()` checks the kernel (below).
///
/// Its value is the constant of the same name, so `QuoteReader::in_world(Host)` reads as it
/// should.
///
/// Its one parameter is its clock, a [`ProcessClock`] it reads without storing:
/// [`SystemClock`] by default. A world on any other process clock is `Host::<C>::default()`.
///
/// **The kernel floor.** [`Host::checked`] refuses a kernel older than Linux 7.0 once, at
/// startup, with a typed [`KernelTooOld`]; [`Host::new`] and the constant `Host` do not check.
/// A program that skips the check runs its calls directly, and a call that needs a newer kernel
/// fails as that kernel fails it. In debug builds, `fs()` also panics at its first use on an
/// older kernel, naming the skipped check; release builds carry no check on any call.
///
/// ```
/// use worldports::{Host, KernelTooOld};
///
/// fn main() -> Result<(), KernelTooOld> {
///     let host = Host::checked()?; // refuses a kernel older than Linux 7.0
///     // build the program's root in `host`: `QuoteReader::in_world(host)`
///     # let _ = host;
///     Ok(())
/// }
/// ```
///
/// A clock a test moves by hand is not a process clock: it goes through `parts!`.
///
/// ```compile_fail,E0277
/// use worldports::{Host, ManualClock};
///
/// let w: Host<ManualClock> = Host::default();
/// // error[E0277]: `ManualClock` is not a process clock: compose it with `parts! { clock: .. }`
/// ```
pub struct Host<C: ProcessClock = SystemClock> {
    clock: PhantomData<fn() -> C>,
}

/// The production world on the system clock, as a value: `QuoteReader::in_world(Host)`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `in_world(Host)`")]
pub const Host: Host = Host::new();

const _: () = assert!(size_of::<Host>() == 0, "`Host` is zero-sized");

impl Host {
    /// Returns the production world on the system clock, without the kernel check: the constant
    /// [`Host`](const@Host) is this value.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self { clock: PhantomData }
    }

    /// Returns the production world after checking, once per process, that the kernel is
    /// Linux 7.0 or later.
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`] when the running kernel is older than Linux 7.0, or names no version.
    pub fn checked() -> Result<Self, KernelTooOld> {
        KernelVersion::running().map(|_| Self::new())
    }
}

impl<C: ProcessClock> Default for Host<C> {
    /// Returns the production world on clock `C`, without the kernel check.
    #[inline]
    fn default() -> Self {
        Self { clock: PhantomData }
    }
}

impl<C: ProcessClock> Clone for Host<C> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: ProcessClock> Copy for Host<C> {}

// Every value of one `Host<C>` is the same value: it is zero-sized.
impl<C: ProcessClock> PartialEq for Host<C> {
    #[inline]
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<C: ProcessClock> Eq for Host<C> {}

impl<C: ProcessClock> hash::Hash for Host<C> {
    #[inline]
    fn hash<H: hash::Hasher>(&self, _: &mut H) {}
}

impl<C: ProcessClock> fmt::Debug for Host<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Host<{}>", without_paths(any::type_name::<C>()))
    }
}

/// Returns a type's name with every path dropped: `a::Foo<b::Bar>` is `Foo<Bar>`.
pub(super) fn without_paths(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut segment = 0;
    for (i, c) in name.char_indices() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            if name[i..].starts_with("::") {
                out.truncate(segment);
            }
        } else {
            segment = out.len() + c.len_utf8();
        }
        if c != ':' {
            out.push(c);
        }
    }
    out
}

impl<C: ProcessClock> World for Host<C> {
    type Clock = C;
    type Fs = StdFs;
    type Env = StdEnv;

    #[inline]
    fn clock(&self) -> C {
        C::process().clone()
    }

    #[inline]
    #[track_caller]
    fn fs(&self) -> &StdFs {
        kernel::backstop();
        &StdFs
    }

    #[inline]
    fn env(&self) -> &StdEnv {
        &StdEnv
    }
}
