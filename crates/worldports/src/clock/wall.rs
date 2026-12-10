//! `WallTime`: the wall clock's reading, a calendar time; `WallClockId`, which wall clock to read.

use core::{fmt, ops, str::FromStr, time::Duration};

#[cfg(feature = "serde")]
use serde::{
    Deserialize, Deserializer,
    de::{self, Visitor},
};
use thiserror::Error;

const NANOS: i64 = 1_000_000_000;

/// A calendar time: nanoseconds since 1970-01-01T00:00:00Z, negative before it, shown as
/// RFC 3339.
///
/// It is what the wall clock reads (`os.clock_gettime(WallClockId::Realtime)`), what the kernel
/// stamps a received packet with, and what a file's times are: a signature date, a certificate's
/// validity, a log line's time, an exchange's stamp. An `i64` of nanoseconds spans the years 1677
/// to 2262.
///
/// It is never a deadline: no wait takes one, and it does not convert into a
/// [`Timestamp`](crate::Timestamp). The one route from a calendar time to a deadline is a
/// duration measured at the moment of waiting:
/// `w.clock().now() + close.saturating_since(os.clock_gettime(WallClockId::Realtime))`.
///
/// ```
/// use std::time::Duration;
///
/// use worldports::WallTime;
///
/// let open: WallTime = "2026-12-09T14:30:00Z".parse()?;
/// let quote = WallTime::parse_rfc3339("2026-12-09T09:31:30.25-05:00")?;
/// assert_eq!(quote.saturating_since(open), Duration::from_millis(90_250));
/// assert_eq!(quote.to_string(), "2026-12-09T14:31:30.250000000Z");
/// assert_eq!(WallTime::from_unix_nanos(-1).to_string(), "1969-12-31T23:59:59.999999999Z");
/// # Ok::<(), worldports::ParseWallTimeError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct WallTime(i64);

impl WallTime {
    /// The Unix epoch, `1970-01-01T00:00:00Z`.
    pub const EPOCH: Self = Self(0);

    /// Returns the calendar time `nanos` nanoseconds after the epoch, or before it when negative.
    #[must_use]
    pub const fn from_unix_nanos(nanos: i64) -> Self {
        Self(nanos)
    }

    /// Returns the nanoseconds since the epoch, negative before it.
    #[must_use]
    pub const fn as_unix_nanos(self) -> i64 {
        self.0
    }

    /// Returns the time from `earlier` to `self`, or zero when `earlier` is later.
    #[must_use]
    pub const fn saturating_since(self, earlier: Self) -> Duration {
        if self.0 > earlier.0 { Duration::from_nanos(self.0.abs_diff(earlier.0)) } else { Duration::ZERO }
    }

    /// Returns `self + d`, or `None` past the year 2262.
    #[must_use]
    pub fn checked_add(self, d: Duration) -> Option<Self> {
        i64::try_from(d.as_nanos()).ok().and_then(|n| self.0.checked_add(n)).map(Self)
    }

    /// Returns `self - d`, or `None` before the year 1677.
    #[must_use]
    pub fn checked_sub(self, d: Duration) -> Option<Self> {
        i64::try_from(d.as_nanos()).ok().and_then(|n| self.0.checked_sub(n)).map(Self)
    }

    /// Reads RFC 3339 text with a `Z` or `±hh:mm` offset and up to nine fraction digits:
    /// `2026-12-09T14:30:00Z`, `2026-12-09T09:30:00.25-05:00`.
    ///
    /// The date must exist (`2026-02-29` does not; `2028-02-29` does), and the offset is at most
    /// `±23:59`. A seconds field of `60` (a leap second) is accepted in any minute, as RFC 3339's
    /// grammar allows, and read as the first second of the next minute, since a `WallTime` counts
    /// no leap seconds.
    ///
    /// # Errors
    ///
    /// [`ParseWallTimeError::Shape`] for text of any other shape or a date that does not exist,
    /// and [`ParseWallTimeError::OutOfRange`] for a time before 1677 or after 2262.
    pub fn parse_rfc3339(text: &str) -> Result<Self, ParseWallTimeError> {
        const BAD: ParseWallTimeError = ParseWallTimeError::Shape;
        let b = text.as_bytes();
        let num = |r: ops::Range<usize>| -> Result<i64, ParseWallTimeError> {
            let digits = b.get(r).ok_or(BAD)?;
            if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                return Err(BAD);
            }
            Ok(digits.iter().fold(0, |acc, d| acc * 10 + i64::from(d - b'0')))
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
        let mut nanos = 0;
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
            nanos = num(start..i)? * 10i64.pow(u32::try_from(9 - digits).map_err(|_| BAD)?);
        }
        let offset = match b.get(i) {
            Some(b'Z' | b'z') if i + 1 == b.len() => 0,
            Some(&sign @ (b'+' | b'-')) if i + 6 == b.len() && b[i + 3] == b':' => {
                let (oh, om) = (num(i + 1..i + 3)?, num(i + 4..i + 6)?);
                if oh > 23 || om > 59 {
                    return Err(BAD);
                }
                if sign == b'-' { -(oh * 3600 + om * 60) } else { oh * 3600 + om * 60 }
            }
            _ => return Err(BAD),
        };
        let secs = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
        // In `i128`, so the first second before `i64::MIN`'s, plus its fraction, still adds up.
        i64::try_from(i128::from(secs) * i128::from(NANOS) + i128::from(nanos))
            .map(Self)
            .map_err(|_| ParseWallTimeError::OutOfRange)
    }
}

/// Why [`WallTime::parse_rfc3339`] refused its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ParseWallTimeError {
    /// The text is not RFC 3339 with a `Z` or `±hh:mm` offset and at most nine fraction digits.
    #[error("not an RFC 3339 time such as `2026-12-09T14:30:00Z`")]
    Shape,
    /// The time is before 1677 or after 2262, which an `i64` of nanoseconds cannot hold.
    #[error("a time outside the years 1677 to 2262")]
    OutOfRange,
}

impl FromStr for WallTime {
    type Err = ParseWallTimeError;

    /// Reads RFC 3339 text, as [`WallTime::parse_rfc3339`] does.
    fn from_str(text: &str) -> Result<Self, ParseWallTimeError> {
        Self::parse_rfc3339(text)
    }
}

impl ops::Add<Duration> for WallTime {
    type Output = Self;

    /// Returns the time `d` after `self`.
    ///
    /// # Panics
    ///
    /// When the sum is past the year 2262; [`WallTime::checked_add`] returns `None` there.
    fn add(self, d: Duration) -> Self {
        self.checked_add(d).expect("WallTime + Duration stays before the year 2262")
    }
}

impl ops::Sub<Duration> for WallTime {
    type Output = Self;

    /// Returns the time `d` before `self`.
    ///
    /// # Panics
    ///
    /// When the difference is before the year 1677; [`WallTime::checked_sub`] returns `None`
    /// there.
    fn sub(self, d: Duration) -> Self {
        self.checked_sub(d).expect("WallTime - Duration stays after the year 1677")
    }
}

/// The number of days in `month` (1 to 12) of `year`, by the Gregorian calendar.
const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

// Howard Hinnant's civil-date algorithms (public domain).
const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

const fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

impl fmt::Display for WallTime {
    /// Writes RFC 3339 in UTC with nine fraction digits, so every stamp in a log has one width.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secs = self.0.div_euclid(NANOS);
        let nanos = self.0.rem_euclid(NANOS);
        let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
        let r = secs.rem_euclid(86_400);
        write!(f, "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{nanos:09}Z", r / 3600, r % 3600 / 60, r % 60)
    }
}

impl fmt::Debug for WallTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Reads a calendar time from its RFC 3339 text: `close: 2026-12-09T21:00:00Z`.
#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for WallTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Rfc3339;
        impl Visitor<'_> for Rfc3339 {
            type Value = WallTime;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an RFC 3339 time such as `2026-12-09T21:00:00Z`")
            }
            fn visit_str<E: de::Error>(self, text: &str) -> Result<WallTime, E> {
                WallTime::parse_rfc3339(text).map_err(E::custom)
            }
        }
        d.deserialize_str(Rfc3339)
    }
}

/// Which of the kernel's wall clocks `os.clock_gettime` reads.
///
/// It selects a wall clock only: there is no monotonic or boot clock here, because a second
/// step-free source beside `w.clock().now()` would let a program compute deadlines a simulated
/// world could not move.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum WallClockId {
    /// `CLOCK_REALTIME`: UTC as the machine keeps it, stepped by an operator or by NTP.
    Realtime,
    /// `CLOCK_TAI`: International Atomic Time, `Realtime` plus the leap-second offset the kernel
    /// was given.
    Tai,
}
