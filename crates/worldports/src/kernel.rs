//! The kernel floor as values: `KernelVersion` and `KernelTooOld`. Reading the running kernel is
//! an implementation's job.
//!
//! Design: .notes/design/WORLDPORTS.md §07

use core::fmt;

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
        release_version(release).map(|(major, minor)| Self::new(major, minor))
    }

    /// Returns the version `release` names when it is [`REQUIRED`](Self::REQUIRED) or later.
    ///
    /// A world checks the release it runs on, or the one it declares, with this.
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
}

impl fmt::Display for KernelVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The kernel is older than Linux 7.0, or names no version: worldports refuses to run on it.
///
/// [`World::check_kernel`](crate::World::check_kernel) returns it from a program's startup check.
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

// The release parser. It is kept identical, character for character, with the other one that
// guards Linux 7.0, and so is the `RELEASES` table in the tests: change one only with the other.
fn release_version(release: &str) -> Option<(u32, u32)> {
    let (major, rest) = release.trim_end().split_once('.')?;
    let minor = &rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())];
    Some((digits(major)?, digits(minor)?))
}
fn digits(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests;
