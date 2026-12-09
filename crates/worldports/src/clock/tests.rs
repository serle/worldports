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
        "2026-12-09T14:30:00",
        "2026-12-09T14:30:00.Z",
        "2026-12-09T14:30:00.0000000001Z",
        "2026-12-09T14:30:00+0100",
    ] {
        assert_eq!(Timestamp::parse_rfc3339(bad), Err(ParseTimestampError::Shape), "{bad:?}");
    }
    assert_eq!(Timestamp::parse_rfc3339("1969-12-31T23:59:59Z"), Err(ParseTimestampError::BeforeEpoch));
    assert_eq!(Timestamp::parse_rfc3339("2600-01-01T00:00:00Z"), Err(ParseTimestampError::PastRange));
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
        },
        task::Wake,
    };

    use crate::{Clock, ClockSpawn, ManualClock, Timestamp};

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
    fn a_blocked_thread_wakes_when_the_clock_reaches_its_deadline() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let deadline = clock.now() + Duration::from_millis(500);
        let worker = clock.clone();
        let joined = clock.spawn(move || {
            worker.block_until(deadline);
            worker.now()
        });
        // The worker may block before or after this advance; either way it sees the deadline passed.
        clock.advance_to(deadline);
        assert_eq!(joined.join(), deadline);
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
