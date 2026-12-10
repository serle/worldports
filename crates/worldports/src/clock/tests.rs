//! Unit tests of `Timestamp` text and arithmetic.

use core::time::Duration;

use super::{ParseTimestampError, Timestamp};

#[test]
fn rfc3339_round_trips_whole_and_fractional_seconds() {
    for text in [
        "1970-01-01T00:00:00Z",
        "2026-12-09T14:30:00Z",
        "2026-12-09T14:30:00.5Z",
        "2026-12-09T14:30:00.000000001Z",
        "2554-07-21T23:34:33Z",
    ] {
        let t = Timestamp::parse_rfc3339(text).expect(text);
        assert_eq!(t.to_string(), text);
    }
}

#[test]
fn offsets_are_folded_into_utc() {
    let utc = Timestamp::parse_rfc3339("2026-12-09T14:30:00Z").expect("utc");
    assert_eq!(Timestamp::parse_rfc3339("2026-12-09T09:30:00-05:00"), Ok(utc));
    assert_eq!(Timestamp::parse_rfc3339("2026-12-09T15:30:00+01:00"), Ok(utc));
    assert_eq!("2026-12-09t14:30:00z".parse::<Timestamp>(), Ok(utc));
}

#[test]
fn malformed_and_out_of_range_text_is_refused_by_kind() {
    for bad in [
        "",
        "2026-12-09",
        "2026-13-09T14:30:00Z",
        "2026-12-09T24:00:00Z",
        "2026-12-09T14:60:00Z",
        "2026-12-09T14:30:61Z",
        "2026-12-09T14:30:00",
        "2026-12-09T14:30:00.Z",
        "2026-12-09T14:30:00.0000000001Z",
        "2026-12-09T14:30:00+0100",
        "2026-12-09T14:30:00+01x00",
        "2026-12-09T14:30:00+01:00x",
        "2026-12-09T14:30:00Zjunk",
        "2026-12-09T14:30:00Z ",
        "2026x12-09T14:30:00Z",
        "2026-12x09T14:30:00Z",
        "2026-12-09x14:30:00Z",
        "2026-12-09T14x30:00Z",
        "2026-12-09T14:30x00Z",
        "2026-12-0aT14:30:00Z",
        "202a-12-09T14:30:00Z",
        "2026-12-09T14:1a:00Z",
    ] {
        assert_eq!(Timestamp::parse_rfc3339(bad), Err(ParseTimestampError::Shape), "{bad:?}");
    }
    assert_eq!(Timestamp::parse_rfc3339("1969-12-31T23:59:59Z"), Err(ParseTimestampError::BeforeEpoch));
    assert_eq!(Timestamp::parse_rfc3339("2600-01-01T00:00:00Z"), Err(ParseTimestampError::PastRange));
}

#[test]
fn dates_that_do_not_exist_and_offsets_past_a_day_are_refused() {
    for bad in [
        "2026-02-31T00:00:00Z",
        "2026-02-29T00:00:00Z",
        "2100-02-29T00:00:00Z",
        "2026-04-31T12:00:00Z",
        "2026-06-31T12:00:00Z",
        "2026-09-31T12:00:00Z",
        "2026-11-31T12:00:00Z",
        "2026-12-32T12:00:00Z",
        "2026-12-00T12:00:00Z",
        "2026-12-09T14:30:00+99:99",
        "2026-12-09T14:30:00-23:60",
        "2026-12-09T14:30:00+24:00",
    ] {
        assert_eq!(Timestamp::parse_rfc3339(bad), Err(ParseTimestampError::Shape), "{bad:?}");
    }
    for leap_day in ["2028-02-29T00:00:00Z", "2000-02-29T00:00:00Z", "2400-02-29T00:00:00Z"] {
        assert!(Timestamp::parse_rfc3339(leap_day).is_ok(), "{leap_day}");
    }
    for last in ["2026-01-31", "2026-02-28", "2026-03-31", "2026-04-30", "2026-07-31", "2026-08-31", "2026-10-31", "2026-12-31"] {
        assert!(Timestamp::parse_rfc3339(&format!("{last}T00:00:00Z")).is_ok(), "{last}");
    }
}

#[test]
fn offsets_with_minutes_are_folded_into_utc() {
    let utc = Timestamp::parse_rfc3339("2026-12-09T14:30:00Z").expect("utc");
    assert_eq!(Timestamp::parse_rfc3339("2026-12-09T20:00:00+05:30"), Ok(utc));
    assert_eq!(Timestamp::parse_rfc3339("2026-12-09T04:45:00-09:45"), Ok(utc));
    assert_eq!(Timestamp::parse_rfc3339("2026-12-10T14:29:00+23:59"), Ok(utc));
    assert_eq!(Timestamp::parse_rfc3339("2026-12-09 14:30:00Z"), Ok(utc));
}

#[test]
fn a_leap_second_is_the_first_second_of_the_next_minute() {
    let next = Timestamp::parse_rfc3339("2027-01-01T00:00:00Z").expect("midnight");
    assert_eq!(Timestamp::parse_rfc3339("2026-12-31T23:59:60Z"), Ok(next));
}

#[test]
fn display_writes_the_calendar_date() {
    // Seconds since the epoch, each computed apart from this crate (`date -u -d <text> +%s`).
    for (secs, text) in [
        (94_694_399, "1972-12-31T23:59:59Z"),
        (946_684_799, "1999-12-31T23:59:59Z"),
        (951_782_400, "2000-02-29T00:00:00Z"),
        (1_709_208_000, "2024-02-29T12:00:00Z"),
        (1_796_806_800, "2026-12-09T09:00:00Z"),
        (4_107_542_400, "2100-03-01T00:00:00Z"),
        (13_569_465_599, "2399-12-31T23:59:59Z"),
        (13_574_585_228, "2400-02-29T06:07:08Z"),
        (18_446_744_073, "2554-07-21T23:34:33Z"),
    ] {
        let t = Timestamp::from_nanos(secs * 1_000_000_000);
        assert_eq!(t.to_string(), text);
        assert_eq!(format!("{t:?}"), text);
        assert_eq!(Timestamp::parse_rfc3339(text), Ok(t));
    }
}

#[test]
fn display_then_parse_is_the_identity_across_the_whole_range() {
    // A fixed linear congruential sequence over all of `u64`, plus both ends.
    let n = if cfg!(miri) { 64 } else { 50_000 };
    let mut x: u64 = 0x2026_1209;
    let mut values = vec![0, 1, u64::MAX];
    for _ in 0..n {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        values.push(x);
    }
    for nanos in values {
        let t = Timestamp::from_nanos(nanos);
        assert_eq!(Timestamp::parse_rfc3339(&t.to_string()), Ok(t), "{nanos}");
    }
}

#[test]
fn arithmetic_saturates_or_reports_the_range() {
    let t = Timestamp::from_nanos(1_000);
    assert_eq!(Timestamp::EPOCH - t, Duration::ZERO);
    assert_eq!(t - Timestamp::EPOCH, Duration::from_nanos(1_000));
    assert_eq!(Timestamp::from_nanos(u64::MAX).checked_add(Duration::from_nanos(1)), None);
    let mut moved = t;
    moved += Duration::from_micros(1);
    assert_eq!(moved.as_nanos(), 2_000);
}
