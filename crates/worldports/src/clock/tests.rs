//! Unit tests of `WallTime` text and arithmetic, `Timestamp` arithmetic, and `TickRate`.

use core::time::Duration;

use super::{ParseWallTimeError, TickRate, Ticks, Timestamp, WallTime};

#[test]
fn rfc3339_round_trips_whole_and_fractional_seconds() {
    for text in [
        ("1970-01-01T00:00:00Z", "1970-01-01T00:00:00.000000000Z"),
        ("2026-12-09T14:30:00Z", "2026-12-09T14:30:00.000000000Z"),
        ("2026-12-09T14:30:00.5Z", "2026-12-09T14:30:00.500000000Z"),
        ("2026-12-09T14:30:00.000000001Z", "2026-12-09T14:30:00.000000001Z"),
        ("2262-04-11T23:47:16.854775807Z", "2262-04-11T23:47:16.854775807Z"),
        ("1677-09-21T00:12:43.145224192Z", "1677-09-21T00:12:43.145224192Z"),
        ("1969-12-31T23:59:59.5Z", "1969-12-31T23:59:59.500000000Z"),
    ] {
        let t = WallTime::parse_rfc3339(text.0).expect(text.0);
        assert_eq!(t.to_string(), text.1);
    }
}

#[test]
fn offsets_are_folded_into_utc() {
    let utc = WallTime::parse_rfc3339("2026-12-09T14:30:00Z").expect("utc");
    assert_eq!(WallTime::parse_rfc3339("2026-12-09T09:30:00-05:00"), Ok(utc));
    assert_eq!(WallTime::parse_rfc3339("2026-12-09T15:30:00+01:00"), Ok(utc));
    assert_eq!("2026-12-09t14:30:00z".parse::<WallTime>(), Ok(utc));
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
        assert_eq!(WallTime::parse_rfc3339(bad), Err(ParseWallTimeError::Shape), "{bad:?}");
    }
    assert_eq!(WallTime::parse_rfc3339("1969-12-31T23:59:59Z"), Ok(WallTime::from_unix_nanos(-1_000_000_000)));
    assert_eq!(WallTime::parse_rfc3339("1600-01-01T00:00:00Z"), Err(ParseWallTimeError::OutOfRange));
    assert_eq!(WallTime::parse_rfc3339("2600-01-01T00:00:00Z"), Err(ParseWallTimeError::OutOfRange));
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
        assert_eq!(WallTime::parse_rfc3339(bad), Err(ParseWallTimeError::Shape), "{bad:?}");
    }
    for leap_day in ["2028-02-29T00:00:00Z", "2000-02-29T00:00:00Z", "2096-02-29T00:00:00Z"] {
        assert!(WallTime::parse_rfc3339(leap_day).is_ok(), "{leap_day}");
    }
    for last in ["2026-01-31", "2026-02-28", "2026-03-31", "2026-04-30", "2026-07-31", "2026-08-31", "2026-10-31", "2026-12-31"] {
        assert!(WallTime::parse_rfc3339(&format!("{last}T00:00:00Z")).is_ok(), "{last}");
    }
}

#[test]
fn offsets_with_minutes_are_folded_into_utc() {
    let utc = WallTime::parse_rfc3339("2026-12-09T14:30:00Z").expect("utc");
    assert_eq!(WallTime::parse_rfc3339("2026-12-09T20:00:00+05:30"), Ok(utc));
    assert_eq!(WallTime::parse_rfc3339("2026-12-09T04:45:00-09:45"), Ok(utc));
    assert_eq!(WallTime::parse_rfc3339("2026-12-10T14:29:00+23:59"), Ok(utc));
    assert_eq!(WallTime::parse_rfc3339("2026-12-09 14:30:00Z"), Ok(utc));
}

#[test]
fn a_leap_second_is_the_first_second_of_the_next_minute() {
    let next = WallTime::parse_rfc3339("2027-01-01T00:00:00Z").expect("midnight");
    assert_eq!(WallTime::parse_rfc3339("2026-12-31T23:59:60Z"), Ok(next));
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
        (-1, "1969-12-31T23:59:59Z"),
        (-86_400, "1969-12-31T00:00:00Z"),
        (-2_208_988_800, "1900-01-01T00:00:00Z"),
    ] {
        let t = WallTime::from_unix_nanos(secs * 1_000_000_000);
        let shown = text.replace('Z', ".000000000Z");
        assert_eq!(t.to_string(), shown);
        assert_eq!(format!("{t:?}"), shown);
        assert_eq!(WallTime::parse_rfc3339(text), Ok(t));
    }
}

#[test]
fn display_then_parse_is_the_identity_across_the_whole_range() {
    // A fixed linear congruential sequence over all of `i64`, plus both ends.
    let n = if cfg!(miri) { 64 } else { 50_000 };
    let mut x: u64 = 0x2026_1209;
    let mut values = vec![0, 1, -1, i64::MAX, i64::MIN];
    for _ in 0..n {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        values.push(i64::from_ne_bytes(x.to_ne_bytes()));
    }
    for nanos in values {
        let t = WallTime::from_unix_nanos(nanos);
        assert_eq!(WallTime::parse_rfc3339(&t.to_string()), Ok(t), "{nanos}");
    }
}

#[test]
fn arithmetic_saturates_or_reports_the_range() {
    let t = Timestamp::from_nanos(1_000);
    assert_eq!(Timestamp::ZERO - t, Duration::ZERO);
    assert_eq!(t - Timestamp::ZERO, Duration::from_nanos(1_000));
    assert_eq!(t - Duration::from_micros(5), Timestamp::ZERO);
    assert_eq!(Timestamp::from_nanos(u64::MAX).checked_add(Duration::from_nanos(1)), None);
    let mut moved = t;
    moved += Duration::from_micros(1);
    assert_eq!(moved.as_nanos(), 2_000);
    let w = WallTime::from_unix_nanos(-5);
    assert_eq!(WallTime::EPOCH.saturating_since(w), Duration::from_nanos(5));
    assert_eq!(w.saturating_since(WallTime::EPOCH), Duration::ZERO);
    assert_eq!(
        WallTime::from_unix_nanos(i64::MAX).saturating_since(WallTime::from_unix_nanos(i64::MIN)),
        Duration::from_nanos(u64::MAX)
    );
    assert_eq!(WallTime::from_unix_nanos(i64::MIN).checked_sub(Duration::from_nanos(1)), None);
}

#[test]
fn a_timestamp_shows_the_time_since_its_anchor_never_a_date() {
    assert_eq!(Timestamp::from_nanos(12_345_678_000).to_string(), "t+12.345678s");
    assert_eq!(Timestamp::ZERO.to_string(), "t+0s");
    assert_eq!(format!("{:?}", Timestamp::from_nanos(1)), "t+0.000000001s");
}

#[test]
fn tick_rates_round_trip_within_a_tick() {
    // About 3.2 GHz: 0.3125 ns per tick.
    let rate = TickRate::from_parts(1_342_177_280, 32);
    for n in [0_u64, 1, 40, 1_000_000, 3_200_000_000, u64::MAX >> 8] {
        let back = rate.to_ticks(rate.to_duration(n));
        assert!(back.abs_diff(n) <= 4, "{n} -> {back}");
    }
    assert_eq!(TickRate::from_parts(7, 99).parts(), (7, 63));
    assert_eq!(TickRate::from_parts(0, 0).to_ticks(Duration::from_secs(1)), u64::MAX);
    assert_eq!(TickRate::NANOS.to_duration(1_500), Duration::from_nanos(1_500));
    assert_eq!(Ticks::from_raw(3).wrapping_since(Ticks::from_raw(u64::MAX)), 4);
}
