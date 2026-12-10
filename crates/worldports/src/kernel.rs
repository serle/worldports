//! The kernel floor as values: `KernelVersion`, `KernelTooOld`, a device's floor and the
//! refusal of a call above it. Reading the running kernel is
//! an implementation's job.

use core::fmt;
use std::io;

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
        Self::check_release_against(release, Self::REQUIRED)
    }

    /// Returns the version `release` names when it is `floor` or later.
    ///
    /// # Errors
    ///
    /// [`KernelTooOld`], naming `floor`, when the release is older or names no version.
    pub fn check_release_against(release: &str, floor: Self) -> Result<Self, KernelTooOld> {
        match Self::of_release(release) {
            Some(v) if v >= floor => Ok(v),
            _ => Err(KernelTooOld {
                found: release.into(),
                required: floor,
            }),
        }
    }
}

impl fmt::Display for KernelVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The kernel is older than the floor (Linux 7.0, or a device's), or names no version:
/// worldports refuses to run on it.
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

    /// Returns the floor the release was checked against: [`KernelVersion::REQUIRED`], or a
    /// device's.
    #[must_use]
    pub const fn required(&self) -> KernelVersion {
        self.required
    }
}

/// A device target's kernel floor: the vendor's stock kernel that code on the device's own
/// processor runs on, which may be older than [`KernelVersion::REQUIRED`].
///
/// ```
/// use worldports::{DeviceFloor, KernelVersion};
///
/// assert_eq!(DeviceFloor::BLUEFIELD.version, KernelVersion::new(6, 8));
/// let floor = DeviceFloor::BLUEFIELD.version;
/// assert!(KernelVersion::check_release_against("6.8.0-1012-bluefield", floor).is_ok());
/// assert_eq!(KernelVersion::check_release_against("6.7.4", floor).unwrap_err().required(), floor);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DeviceFloor {
    /// The device's name, for messages: `"BlueField"`.
    pub name: &'static str,
    /// The oldest kernel the device runs.
    pub version: KernelVersion,
}

impl DeviceFloor {
    /// A BlueField DPU's Arm cores: Linux 6.8, its stock image.
    pub const BLUEFIELD: Self = Self {
        name: "BlueField",
        version: KernelVersion::new(6, 8),
    };
}

/// A kernel feature newer than a device floor, which a call needs: the payload's name in
/// [`BelowFloor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KernelFeature {
    /// A thread's own pidfd (`PIDFD_THREAD`): `Threads::spawn` takes its fallback below it.
    ThreadPidfd,
    /// A pidfd's own inode (pidfs), read by `statx` as a process's identity.
    PidfsIdentity,
    /// `PIDFD_GET_INFO` with the exit information, which a worker's `wait` reads.
    PidfdExitInfo,
    /// `RWF_ATOMIC`: an untorn write.
    AtomicWrite,
    /// `FALLOC_FL_WRITE_ZEROES`.
    WriteZeroes,
}

impl KernelFeature {
    /// Returns the first mainline kernel with the feature.
    #[must_use]
    pub const fn since(self) -> KernelVersion {
        match self {
            Self::ThreadPidfd | Self::PidfsIdentity => KernelVersion::new(6, 9),
            Self::PidfdExitInfo => KernelVersion::new(6, 15),
            Self::AtomicWrite => KernelVersion::new(6, 11),
            Self::WriteZeroes => KernelVersion::new(6, 17),
        }
    }
}

/// The payload of `ErrorKind::Unsupported` from a call its kernel's floor lacks: which feature,
/// and the floor.
///
/// ```
/// use std::io;
///
/// use worldports::{BelowFloor, KernelFeature, KernelVersion};
///
/// let e: io::Error = BelowFloor { feature: KernelFeature::AtomicWrite, floor: KernelVersion::new(6, 8) }.into();
/// assert_eq!(e.kind(), io::ErrorKind::Unsupported);
/// assert_eq!(BelowFloor::of(&e).map(|b| b.feature), Some(KernelFeature::AtomicWrite));
/// assert_eq!(e.to_string(), "AtomicWrite needs Linux 6.11; this device's floor is 6.8");
/// assert!(BelowFloor::of(&io::Error::from(io::ErrorKind::Unsupported)).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("{feature:?} needs Linux {}; this device's floor is {floor}", .feature.since())]
pub struct BelowFloor {
    /// The feature the call needs.
    pub feature: KernelFeature,
    /// The kernel's floor.
    pub floor: KernelVersion,
}

impl BelowFloor {
    /// Returns the refusal `e` carries, if it is one.
    #[must_use]
    pub fn of(e: &io::Error) -> Option<&Self> {
        e.get_ref()?.downcast_ref()
    }
}

impl From<BelowFloor> for io::Error {
    fn from(b: BelowFloor) -> Self {
        Self::new(io::ErrorKind::Unsupported, b)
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
