//! The cycle counter: `Ticks`, a reading; `TickRate`, its conversion to time; `TickRateError`.

use alloc::string::String;
use core::{num::NonZeroI32, time::Duration};

use thiserror::Error;

/// A reading of the processor's cycle counter (`rdtsc` on x86-64, `CNTVCT_EL0` on `AArch64`), from
/// [`Clock::ticks`](crate::Clock::ticks).
///
/// A count is a measurement, not a time: it becomes a `Duration` only through the clock's
/// [`TickRate`], and it is not entropy (a count used as a sequence number is the same for every
/// connection opened at one instant of a simulated world).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Ticks(u64);

impl Ticks {
    /// Returns the reading `n`: how a world that is not the real machine states its counter.
    #[must_use]
    pub const fn from_raw(n: u64) -> Self {
        Self(n)
    }

    /// Returns the counter's value.
    #[must_use]
    pub const fn as_raw(self) -> u64 {
        self.0
    }

    /// Returns the ticks from `earlier` to `self`, wrapping as the counter does.
    #[must_use]
    pub const fn wrapping_since(self, earlier: Self) -> u64 {
        self.0.wrapping_sub(earlier.0)
    }
}

/// The cycle counter's rate, as a fixed-point conversion: `ns = (ticks × mult) >> shift`.
///
/// It is written into a shared header with [`parts`](Self::parts) beside a wall anchor, so a
/// reader in another process converts the stamps with [`from_parts`](Self::from_parts).
///
/// ```
/// use std::time::Duration;
///
/// use worldports::TickRate;
///
/// // A 3 GHz counter: a third of a nanosecond per tick.
/// let rate = TickRate::from_parts(0x5555_5555, 32);
/// assert_eq!(rate.to_duration(3_000_000_000).as_millis(), 999);
/// assert_eq!(TickRate::from_parts(rate.parts().0, rate.parts().1), rate);
/// let n = rate.to_ticks(Duration::from_micros(10));
/// assert!(rate.to_duration(n).abs_diff(Duration::from_micros(10)) < Duration::from_nanos(2));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TickRate {
    mult: u32,
    shift: u16,
}

impl TickRate {
    /// One tick per nanosecond: the rate of a counter that is a clock's nanosecond reading.
    pub const NANOS: Self = Self { mult: 1, shift: 0 };

    /// Returns the rate `ns = (ticks × mult) >> shift`. A `shift` above 63 is taken as 63.
    #[must_use]
    pub const fn from_parts(mult: u32, shift: u16) -> Self {
        Self {
            mult,
            shift: if shift > 63 { 63 } else { shift },
        }
    }

    /// Returns `(mult, shift)`, as [`from_parts`](Self::from_parts) takes them.
    #[must_use]
    pub const fn parts(self) -> (u32, u16) {
        (self.mult, self.shift)
    }

    /// Returns the time `ticks` counts stand for.
    #[must_use]
    pub fn to_duration(self, ticks: u64) -> Duration {
        let ns = (u128::from(ticks) * u128::from(self.mult)) >> self.shift;
        Duration::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX))
    }

    /// Returns the ticks in `d`: a timeout precomputed as a count, so a hot loop compares counts.
    /// A zero rate answers `u64::MAX`.
    #[must_use]
    pub fn to_ticks(self, d: Duration) -> u64 {
        if self.mult == 0 {
            return u64::MAX;
        }
        let ticks = (d.as_nanos() << self.shift).div_ceil(u128::from(self.mult));
        u64::try_from(ticks).unwrap_or(u64::MAX)
    }
}

/// Why [`Clock::tick_rate`](crate::Clock::tick_rate) has no rate to give, so the counter's
/// counts cannot be read as time.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TickRateError {
    /// The counter is not invariant: its rate changes with the processor's frequency or stops in
    /// a sleep state.
    #[error("the cycle counter is not invariant")]
    NotInvariant,
    /// The kernel's clocksource is not the counter, so the kernel itself does not trust it.
    #[error("the kernel's clocksource is `{0}`, not `tsc`")]
    ClocksourceNotTsc(String),
    /// Reading the counter is disabled for this thread (`PR_SET_TSC`), so a read would fault.
    #[error("the cycle counter is disabled for this thread")]
    CounterDisabled,
    /// No source of the rate answered within its bound.
    #[error("no source of the cycle counter's rate is available")]
    RateUnavailable,
    /// A test's observer refused the call, with this code.
    #[error("the call was refused with code {0}")]
    Refused(NonZeroI32),
}
