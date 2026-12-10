//! Unit tests of `ManualClock`'s waits.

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

    use worldports::{Clock, Spawn, Timestamp};

    use crate::ManualClock;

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
