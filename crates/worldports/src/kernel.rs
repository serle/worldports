//! The kernel floor: `KernelVersion`, `KernelTooOld`, and the running kernel, read once.
//!
//! Design: .notes/design/WORLDPORTS.md §07

use core::{fmt, mem::MaybeUninit};
use std::{io, sync::OnceLock};

use thiserror::Error;

/// A Linux kernel's `major.minor`, the part of a release the floor reads.
///
/// ```
/// use worldports::KernelVersion;
///
/// assert_eq!(KernelVersion::of_release("7.0.0-44-generic"), Some(KernelVersion::REQUIRED));
/// assert_eq!(KernelVersion::of_release("6.8.0-49-generic"), Some(KernelVersion::new(6, 8)));
/// assert_eq!(KernelVersion::of_release("generic"), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KernelVersion {
    major: u32,
    minor: u32,
}

impl KernelVersion {
    /// The oldest kernel worldports runs on: Linux 7.0. Every mainline feature up to it is
    /// assumed, never probed.
    ///
    /// The platform is a scoping choice, not a need of the current calls: one OS at one recent
    /// kernel means no per-feature probes, fallbacks or per-OS branches, and both limits may be
    /// relaxed once the design settles.
    pub const REQUIRED: Self = Self::new(7, 0);

    /// Returns the version `major.minor`.
    #[must_use]
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }

    /// Returns the major number: the `7` of `7.0.0-44-generic`.
    #[must_use]
    pub const fn major(self) -> u32 {
        self.major
    }

    /// Returns the minor number: the `0` of `7.0.0-44-generic`.
    #[must_use]
    pub const fn minor(self) -> u32 {
        self.minor
    }

    /// Returns the version a kernel release names (`7.0.0-44-generic` is 7.0), or `None` when
    /// the text does not begin `<major>.<minor>`.
    #[must_use]
    pub fn of_release(release: &str) -> Option<Self> {
        let (major, rest) = release.split_once('.')?;
        if !major.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let minor = &rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())];
        Some(Self::new(major.parse().ok()?, minor.parse().ok()?))
    }

    /// Returns the version `release` names when it is [`REQUIRED`](Self::REQUIRED) or later.
    ///
    /// A world that declares a kernel of its own checks that release with this, as
    /// [`running`](Self::running) checks the real one.
    ///
    /// ```
    /// use worldports::KernelVersion;
    ///
    /// assert!(KernelVersion::check_release("7.1.3").is_ok());
    /// let refused = KernelVersion::check_release("6.8.0-49-generic").unwrap_err();
    /// assert_eq!(refused.found(), "6.8.0-49-generic");
    /// ```
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`] when the release is older than Linux 7.0, or names no version.
    pub fn check_release(release: &str) -> Result<Self, KernelTooOld> {
        match Self::of_release(release) {
            Some(v) if v >= Self::REQUIRED => Ok(v),
            _ => Err(KernelTooOld {
                found: release.into(),
                required: Self::REQUIRED,
            }),
        }
    }

    /// Returns the running kernel's version, read with `uname(2)` once per process and cached.
    ///
    /// Under Miri, which runs no kernel, it is [`REQUIRED`](Self::REQUIRED).
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`] when the running kernel is older than Linux 7.0, or names no version.
    pub fn running() -> Result<Self, KernelTooOld> {
        running_cached().clone()
    }
}

impl fmt::Display for KernelVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The kernel is older than Linux 7.0, or names no version: worldports refuses to run on it.
///
/// [`Host::checked`](crate::Host::checked) and [`World::check_kernel`](crate::World::check_kernel)
/// return it from a program's startup check.
///
/// ```
/// use worldports::KernelVersion;
///
/// let refused = KernelVersion::check_release("6.8.0-49-generic").unwrap_err();
/// assert_eq!(refused.to_string(), "the kernel is `6.8.0-49-generic`, and worldports needs Linux 7.0 or later");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("the kernel is `{found}`, and worldports needs Linux {required} or later")]
pub struct KernelTooOld {
    found: String,
    required: KernelVersion,
}

impl KernelTooOld {
    /// Returns the release that was refused: `uname -r`'s text, or the one a world declares.
    #[must_use]
    pub fn found(&self) -> &str {
        &self.found
    }

    /// Returns the oldest kernel worldports runs on, [`KernelVersion::REQUIRED`].
    #[must_use]
    pub const fn required(&self) -> KernelVersion {
        self.required
    }
}

/// The running kernel's check, made once per process. The answer is a fact of the process, so
/// it lives in a `static` and a zero-sized world never stores it.
pub(crate) fn running_cached() -> &'static Result<KernelVersion, KernelTooOld> {
    #[cfg(test)]
    if let Some(declared) = tests::declared() {
        return declared;
    }
    static RUNNING: OnceLock<Result<KernelVersion, KernelTooOld>> = OnceLock::new();
    RUNNING.get_or_init(|| {
        if cfg!(miri) {
            return Ok(KernelVersion::REQUIRED);
        }
        match release() {
            Ok(release) => KernelVersion::check_release(&release),
            Err(e) => Err(KernelTooOld {
                found: format!("(no release: uname(2) failed: {e})"),
                required: KernelVersion::REQUIRED,
            }),
        }
    })
}

/// Panics when the running kernel is older than Linux 7.0, in debug builds only: the backstop for
/// a program that skipped its startup check. One cached load after the first call.
#[inline]
#[track_caller]
pub(crate) fn backstop() {
    #[cfg(debug_assertions)]
    if let Err(e) = running_cached() {
        panic!("{e}; call `Host::checked()` at startup to refuse it with a typed error");
    }
}

/// The running kernel's release, `uname -r`.
fn release() -> io::Result<String> {
    // Zeroed, not uninitialised: every field stays initialised even if `uname` writes only the
    // NUL-terminated part of each string.
    let mut uts = MaybeUninit::<libc::utsname>::zeroed();
    // SAFETY: `uts` is valid for writes of one `utsname`, which is all `uname` writes.
    if unsafe { libc::uname(uts.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `uts` was zeroed, and every field of a `utsname` is a `c_char` array, for which all
    // zeros is a valid value; `uname` wrote only `c_char`s over it.
    let uts = unsafe { uts.assume_init() };
    let bytes: Vec<u8> = uts.release.iter().take_while(|c| **c != 0).map(|c| c.to_ne_bytes()[0]).collect();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests;
