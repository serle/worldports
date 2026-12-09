//! `Timestamp`: nanoseconds since the Unix epoch, shown as RFC 3339.
//!
//! Design: .notes/design/WORLDPORTS.md §05

use core::{fmt, ops, str::FromStr, time::Duration};

#[cfg(feature = "serde")]
use serde::{
    Deserialize, Deserializer,
    de::{self, Visitor},
};
use thiserror::Error;

/// An instant on a clock: nanoseconds since 1970-01-01T00:00:00Z, shown as RFC 3339.
///
/// A `u64` of nanoseconds reaches the year 2554. Text is read and written as RFC 3339 in UTC
/// (`2026-12-09T14:30:00Z`).
///
/// ```
/// use std::time::Duration;
///
/// use worldports::Timestamp;
///
/// let open = Timestamp::parse_rfc3339("2026-12-09T14:30:00Z")?;
/// let quote = Timestamp::parse_rfc3339("2026-12-09T09:31:30.25-05:00")?;
/// assert_eq!(quote.saturating_since(open), Duration::from_millis(90_250));
/// assert_eq!(quote.to_string(), "2026-12-09T14:31:30.25Z");
/// # Ok::<(), worldports::ParseTimestampError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Timestamp(u64);

impl Timestamp {
    /// The Unix epoch, `1970-01-01T00:00:00Z`.
    pub const EPOCH: Self = Self(0);

    /// Returns the instant `nanos` nanoseconds after the epoch.
    #[must_use]
    pub const fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    /// Returns the nanoseconds since the epoch.
    #[must_use]
    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    /// Returns the time from `earlier` to `self`, or zero when `earlier` is later.
    #[must_use]
    pub const fn saturating_since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }

    /// Returns `self + d`, or `None` past the year 2554.
    #[must_use]
    pub fn checked_add(self, d: Duration) -> Option<Self> {
        u64::try_from(d.as_nanos()).ok().and_then(|n| self.0.checked_add(n)).map(Self)
    }

    /// Reads RFC 3339 text with a `Z` or `±hh:mm` offset and up to nine fraction digits:
    /// `2026-12-09T14:30:00Z`, `2026-12-09T09:30:00.25-05:00`.
    ///
    /// The date must exist (`2026-02-29` does not; `2028-02-29` does), and the offset is at most
    /// `±23:59`. A seconds field of `60` (a leap second) is accepted in any minute, as RFC 3339's
    /// grammar allows, and read as the first second of the next minute, since a `Timestamp`
    /// counts no leap seconds.
    ///
    /// # Errors
    ///
    /// [`ParseTimestampError::Shape`] for text of any other shape or a date that does not exist,
    /// [`ParseTimestampError::BeforeEpoch`] for an instant before 1970, and
    /// [`ParseTimestampError::PastRange`] for one past the year 2554.
    pub fn parse_rfc3339(text: &str) -> Result<Self, ParseTimestampError> {
        const BAD: ParseTimestampError = ParseTimestampError::Shape;
        let b = text.as_bytes();
        let num = |r: ops::Range<usize>| -> Result<u64, ParseTimestampError> {
            let digits = b.get(r).ok_or(BAD)?;
            if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                return Err(BAD);
            }
            Ok(digits.iter().fold(0, |acc, d| acc * 10 + u64::from(d - b'0')))
        };
        if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
            return Err(BAD);
        }
        let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
        let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
        if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) || hour > 23 || minute > 59 || second > 60 {
            return Err(BAD);
        }
        let mut i = 19;
        let mut nanos = 0u64;
        if b.get(i) == Some(&b'.') {
            let start = i + 1;
            i = start;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            let digits = i - start;
            if digits == 0 || digits > 9 {
                return Err(BAD);
            }
            nanos = num(start..i)? * 10u64.pow(u32::try_from(9 - digits).map_err(|_| BAD)?);
        }
        let offset: i64 = match b.get(i) {
            Some(b'Z' | b'z') if i + 1 == b.len() => 0,
            Some(&sign @ (b'+' | b'-')) if i + 6 == b.len() && b[i + 3] == b':' => {
                let (oh, om) = (num(i + 1..i + 3)?, num(i + 4..i + 6)?);
                if oh > 23 || om > 59 {
                    return Err(BAD);
                }
                let o = i64::try_from(oh * 3600 + om * 60).map_err(|_| BAD)?;
                if sign == b'-' { -o } else { o }
            }
            _ => return Err(BAD),
        };
        let days = days_from_civil(i64::try_from(year).map_err(|_| BAD)?, month, day);
        let secs = days * 86_400 + i64::try_from(hour * 3600 + minute * 60 + second).map_err(|_| BAD)? - offset;
        let secs = u64::try_from(secs).map_err(|_| ParseTimestampError::BeforeEpoch)?;
        secs.checked_mul(1_000_000_000).and_then(|n| n.checked_add(nanos)).map(Self).ok_or(ParseTimestampError::PastRange)
    }
}

/// Why [`Timestamp::parse_rfc3339`] refused its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ParseTimestampError {
    /// The text is not RFC 3339 with a `Z` or `±hh:mm` offset and at most nine fraction digits.
    #[error("not an RFC 3339 instant such as `2026-12-09T14:30:00Z`")]
    Shape,
    /// The instant is before the epoch, which a `Timestamp` cannot hold.
    #[error("an instant before 1970-01-01T00:00:00Z")]
    BeforeEpoch,
    /// The instant is past the year 2554, the last a `u64` of nanoseconds reaches.
    #[error("an instant past the year 2554")]
    PastRange,
}

impl FromStr for Timestamp {
    type Err = ParseTimestampError;

    /// Reads RFC 3339 text, as [`Timestamp::parse_rfc3339`] does.
    fn from_str(text: &str) -> Result<Self, ParseTimestampError> {
        Self::parse_rfc3339(text)
    }
}

impl ops::Add<Duration> for Timestamp {
    type Output = Self;

    /// Returns the instant `d` after `self`.
    ///
    /// # Panics
    ///
    /// When the sum is past the year 2554; [`Timestamp::checked_add`] returns `None` there.
    fn add(self, d: Duration) -> Self {
        self.checked_add(d).expect("Timestamp + Duration stays before the year 2554")
    }
}

impl ops::AddAssign<Duration> for Timestamp {
    /// Moves `self` on by `d`.
    ///
    /// # Panics
    ///
    /// When the sum is past the year 2554.
    fn add_assign(&mut self, d: Duration) {
        *self = *self + d;
    }
}

impl ops::Sub for Timestamp {
    type Output = Duration;

    /// Returns the time between two instants, or zero when `rhs` is later.
    fn sub(self, rhs: Self) -> Duration {
        self.saturating_since(rhs)
    }
}

/// The number of days in `month` (1 to 12) of `year`, by the Gregorian calendar.
const fn days_in_month(year: u64, month: u64) -> u64 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

// Howard Hinnant's civil-date algorithms (public domain).
#[expect(clippy::cast_possible_wrap, reason = "month and day are at most 31")]
fn days_from_civil(y: i64, m: u64, d: u64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

impl fmt::Display for Timestamp {
    /// Writes RFC 3339 in UTC, with a fraction only when there is one, trailing zeros trimmed.
    #[expect(clippy::cast_possible_wrap, reason = "u64 seconds / 86400 fits an i64")]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secs = self.0 / 1_000_000_000;
        let nanos = self.0 % 1_000_000_000;
        let (y, m, d) = civil_from_days((secs / 86_400) as i64);
        let r = secs % 86_400;
        write!(f, "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", r / 3600, r % 3600 / 60, r % 60)?;
        if nanos != 0 {
            let mut n = nanos;
            let mut width = 9;
            while n.is_multiple_of(10) {
                n /= 10;
                width -= 1;
            }
            write!(f, ".{n:0width$}")?;
        }
        f.write_str("Z")
    }
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Reads a timestamp from its RFC 3339 text: `close: 2026-12-09T21:00:00Z`.
#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Rfc3339;
        impl Visitor<'_> for Rfc3339 {
            type Value = Timestamp;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an RFC 3339 instant such as `2026-12-09T21:00:00Z`")
            }
            fn visit_str<E: de::Error>(self, text: &str) -> Result<Timestamp, E> {
                Timestamp::parse_rfc3339(text).map_err(E::custom)
            }
        }
        d.deserialize_str(Rfc3339)
    }
}
