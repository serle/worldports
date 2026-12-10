//! `Timestamp`: an instant on the world's deadline clock, which never steps.

use core::{fmt, ops, time::Duration};

/// An instant on the world's clock: nanoseconds since the clock's anchor, for deadlines and
/// durations only.
///
/// `w.clock().now()` answers one, and every wait takes one as its deadline. The clock never
/// steps (an operator's `date -s` or an NTP step does not move it), so a deadline computed once
/// means the same instant to every call it is passed to. It is process-local: each process
/// anchors its own clock, so a deadline for another process travels as a `Duration`.
///
/// It has no calendar form. A time of day, a signature date or a log stamp is a
/// [`WallTime`](crate::WallTime), and the two do not convert into each other.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::Timestamp;
///
/// let sent = Timestamp::from_nanos(12_345_678_000);
/// let deadline = sent + Duration::from_millis(500);
/// assert_eq!(deadline.saturating_since(sent), Duration::from_millis(500));
/// assert_eq!(sent.to_string(), "t+12.345678s");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Timestamp(u64);

impl Timestamp {
    /// The clock's anchor: the instant its reading started from.
    pub const ZERO: Self = Self(0);

    /// The latest instant: a deadline no wait reaches, for "wait until something happens" in a
    /// world whose clock a test moves.
    pub const MAX: Self = Self(u64::MAX);

    /// Returns the instant `nanos` nanoseconds after the clock's anchor: how a world that is not
    /// the real machine's states an instant of its own clock.
    #[must_use]
    pub const fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    /// Returns the nanoseconds since the clock's anchor.
    #[must_use]
    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    /// Returns the time from `earlier` to `self`, or zero when `earlier` is later.
    #[must_use]
    pub const fn saturating_since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }

    /// Returns `self + d`, or `None` past 584 years after the anchor.
    #[must_use]
    pub fn checked_add(self, d: Duration) -> Option<Self> {
        u64::try_from(d.as_nanos()).ok().and_then(|n| self.0.checked_add(n)).map(Self)
    }

    /// Returns `self - d`, or `None` before the anchor.
    #[must_use]
    pub fn checked_sub(self, d: Duration) -> Option<Self> {
        u64::try_from(d.as_nanos()).ok().and_then(|n| self.0.checked_sub(n)).map(Self)
    }
}

impl ops::Add<Duration> for Timestamp {
    type Output = Self;

    /// Returns the instant `d` after `self`.
    ///
    /// # Panics
    ///
    /// When the sum is past 584 years after the anchor; [`Timestamp::checked_add`] returns
    /// `None` there.
    fn add(self, d: Duration) -> Self {
        self.checked_add(d).expect("Timestamp + Duration stays within 584 years of the anchor")
    }
}

impl ops::AddAssign<Duration> for Timestamp {
    /// Moves `self` on by `d`.
    ///
    /// # Panics
    ///
    /// When the sum is past 584 years after the anchor.
    fn add_assign(&mut self, d: Duration) {
        *self = *self + d;
    }
}

impl ops::Sub<Duration> for Timestamp {
    type Output = Self;

    /// Returns the instant `d` before `self`, or the anchor when `d` reaches past it.
    fn sub(self, d: Duration) -> Self {
        self.checked_sub(d).unwrap_or(Self::ZERO)
    }
}

impl ops::Sub for Timestamp {
    type Output = Duration;

    /// Returns the time between two instants, or zero when `rhs` is later.
    fn sub(self, rhs: Self) -> Duration {
        self.saturating_since(rhs)
    }
}

impl fmt::Display for Timestamp {
    /// Writes the time since the anchor, `t+12.345678s`: never a date.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (secs, nanos) = (self.0 / 1_000_000_000, self.0 % 1_000_000_000);
        write!(f, "t+{secs}")?;
        if nanos != 0 {
            let (mut n, mut width) = (nanos, 9);
            while n.is_multiple_of(10) {
                n /= 10;
                width -= 1;
            }
            write!(f, ".{n:0width$}")?;
        }
        f.write_str("s")
    }
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
