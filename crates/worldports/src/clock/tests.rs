//! Unit tests of `Timestamp` text and arithmetic, and of `ManualClock`'s waits.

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

#[cfg(feature = "std")]
mod manual {
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
        time::Duration,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc::{self, RecvTimeoutError},
        },
        task::Wake,
    };

    use crate::{Clock, ManualClock, Spawn, Timestamp};

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn clones_share_one_timeline_and_never_run_backwards() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let other = clock.clone();
        clock.advance(Duration::from_secs(90));
        assert_eq!(other.now().to_string(), "2026-12-09T14:31:30Z");
        other.advance_to(Timestamp::EPOCH);
        assert_eq!(clock.now().to_string(), "2026-12-09T14:31:30Z");
        assert_eq!(format!("{clock:?}"), "ManualClock(2026-12-09T14:31:30Z)");
        let joined = clock.spawn(|| ());
        assert!(format!("{joined:?}").starts_with("ClockJoin { thread: ThreadId("), "{joined:?}");
        joined.join();
    }

    #[test]
    fn a_sleep_ends_when_the_clock_passes_its_deadline() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let mut sleep = pin!(clock.sleep_until(clock.now() + Duration::from_secs(5)));

        assert_eq!(sleep.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(sleep.as_mut().poll(&mut cx), Poll::Pending, "a re-poll updates its waker in place");
        clock.advance(Duration::from_secs(4));
        assert_eq!(count.0.load(Ordering::SeqCst), 0);
        clock.advance(Duration::from_secs(1));
        assert_eq!(count.0.load(Ordering::SeqCst), 1, "one waker, woken once");
        assert_eq!(sleep.as_mut().poll(&mut cx), Poll::Ready(()));
    }

    #[test]
    fn a_dropped_sleep_is_forgotten() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        {
            let mut sleep = pin!(clock.sleep_until(clock.now() + Duration::from_secs(5)));
            assert_eq!(sleep.as_mut().poll(&mut Context::from_waker(&waker)), Poll::Pending);
        }
        clock.advance(Duration::from_secs(10));
        assert_eq!(count.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn two_sleeps_pending_at_once_both_end_on_one_advance() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let mut first = pin!(clock.sleep_until(clock.now() + Duration::from_secs(5)));
        let mut second = pin!(clock.sleep_until(clock.now() + Duration::from_secs(7)));

        assert_eq!(first.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(second.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(10));
        assert_eq!(count.0.load(Ordering::SeqCst), 2, "each sleep keeps its own waker");
        assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready(()));
        assert_eq!(second.as_mut().poll(&mut cx), Poll::Ready(()));
    }

    // The worker blocks until the deadline and then reports the time it sees. While the clock is
    // short of the deadline, a correct `block_until` never returns, so nothing can arrive: the
    // check below cannot fail on correct code. A `block_until` that returns early sends at once
    // (the clock reads a nanosecond short), and the check sees it unless the worker is held off
    // the CPU for the whole wait, in which case the test passes without proving anything.
    #[test]
    fn a_blocked_thread_waits_until_the_clock_reaches_its_deadline() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let deadline = clock.now() + Duration::from_millis(500);
        clock.advance_to(Timestamp::from_nanos(deadline.as_nanos() - 1));
        let (tx, rx) = mpsc::channel();
        let worker = clock.clone();
        let joined = clock.spawn(move || {
            worker.block_until(deadline);
            tx.send(worker.now()).expect("the test holds the receiver");
        });

        assert_eq!(rx.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout), "returned before its deadline");
        clock.advance_to(deadline);
        assert_eq!(rx.recv(), Ok(deadline));
        joined.join();
    }

    #[test]
    fn a_deadline_already_reached_does_not_block() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        clock.block_until(clock.now());
        clock.block_until(Timestamp::EPOCH);
    }

    #[test]
    #[should_panic(expected = "ManualClock::at(\"14:30\")")]
    fn a_malformed_start_is_reported_where_it_is_written() {
        let _ = ManualClock::at("14:30");
    }

    #[test]
    #[should_panic(expected = "worker failed")]
    fn join_resumes_the_threads_panic() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        clock.spawn(|| panic!("worker failed")).join();
    }
}
