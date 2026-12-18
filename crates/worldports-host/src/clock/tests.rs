//! Unit tests of `ManualClock`'s waits, without a scheduler hook and with one.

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
        thread,
    };

    use worldports::{Clock, Timestamp};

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
        assert_eq!(other.now().to_string(), "t+90s");
        other.advance_to(Timestamp::ZERO);
        assert_eq!(clock.now().to_string(), "t+90s");
        assert_eq!(format!("{clock:?}"), "ManualClock(t+90s)");
    }

    #[test]
    fn a_sleep_ends_when_the_clock_passes_its_deadline() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let mut sleep = pin!(clock.sleep_by_async(clock.now() + Duration::from_secs(5)));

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
            let mut sleep = pin!(clock.sleep_by_async(clock.now() + Duration::from_secs(5)));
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
        let mut first = pin!(clock.sleep_by_async(clock.now() + Duration::from_secs(5)));
        let mut second = pin!(clock.sleep_by_async(clock.now() + Duration::from_secs(7)));

        assert_eq!(first.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(second.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(10));
        assert_eq!(count.0.load(Ordering::SeqCst), 2, "each sleep keeps its own waker");
        assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready(()));
        assert_eq!(second.as_mut().poll(&mut cx), Poll::Ready(()));
    }

    // The worker blocks until the deadline and then reports the time it sees. While the clock is
    // short of the deadline, a correct `sleep_by` never returns, so nothing can arrive: the
    // check below cannot fail on correct code. A `sleep_by` that returns early sends at once
    // (the clock reads a nanosecond short), and the check sees it unless the worker is held off
    // the CPU for the whole wait, in which case the test passes without proving anything.
    #[test]
    fn a_blocked_thread_waits_until_the_clock_reaches_its_deadline() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let deadline = clock.now() + Duration::from_millis(500);
        clock.advance_to(Timestamp::from_nanos(deadline.as_nanos() - 1));
        let (tx, rx) = mpsc::channel();
        let worker = clock.clone();
        let joined = thread::spawn(move || {
            worker.sleep_by(deadline);
            tx.send(worker.now()).expect("the test holds the receiver");
        });

        assert_eq!(rx.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout), "returned before its deadline");
        clock.advance_to(deadline);
        assert_eq!(rx.recv(), Ok(deadline));
        joined.join().expect("the worker does not panic");
    }

    #[test]
    fn a_deadline_already_reached_does_not_block() {
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        clock.sleep_by(clock.now());
        clock.sleep_by(Timestamp::ZERO);
    }

    #[test]
    #[should_panic(expected = "ManualClock::at(\"14:30\")")]
    fn a_malformed_start_is_reported_where_it_is_written() {
        let _ = ManualClock::at("14:30");
    }
}

mod hooked {
    use core::time::Duration;
    use std::{
        sync::{
            Condvar, Mutex, PoisonError,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        },
        thread,
        time::Instant,
        vec::Vec,
    };

    use worldports::{Clock, Scheduler, set_scheduler};

    use crate::ManualClock;

    /// A scheduler that counts its points and wakes, and blocks a thread on its own condition
    /// variable, which only `advanced` signals.
    struct Counting {
        points: AtomicUsize,
        wakes: AtomicUsize,
        blocked: AtomicBool,
        moved: Mutex<()>,
        woken: Condvar,
    }

    impl Counting {
        const fn new() -> Self {
            Self {
                points: AtomicUsize::new(0),
                wakes: AtomicUsize::new(0),
                blocked: AtomicBool::new(false),
                moved: Mutex::new(()),
                woken: Condvar::new(),
            }
        }
    }

    impl Scheduler for Counting {
        fn point(&self) {
            self.points.fetch_add(1, SeqCst);
        }
        fn block(&self, _: worldports::Timestamp, ready: &dyn Fn() -> bool) {
            let give_up = Instant::now() + Duration::from_secs(10);
            let mut held = self.moved.lock().unwrap_or_else(PoisonError::into_inner);
            self.blocked.store(true, SeqCst);
            while !ready() {
                assert!(Instant::now() < give_up, "blocked in the scheduler, never woken by an advance");
                held = self.woken.wait_timeout(held, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
            }
        }
        fn advanced(&self, _: worldports::Timestamp) {
            self.wakes.fetch_add(1, SeqCst);
            let _held = self.moved.lock().unwrap_or_else(PoisonError::into_inner);
            self.woken.notify_all();
        }
    }

    #[test]
    fn now_is_a_point_on_a_thread_with_a_scheduler_and_formatting_is_not() {
        static HOOK: Counting = Counting::new();
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        thread::spawn(move || {
            let _ = clock.now();
            assert_eq!(HOOK.points.load(SeqCst), 0, "no hook, no point");
            let _ = set_scheduler(Some(&HOOK));
            let _ = clock.now();
            let _ = clock.now();
            let _ = format!("{clock:?}");
            assert_eq!(HOOK.points.load(SeqCst), 2);
        })
        .join()
        .expect("the reader does not panic");
    }

    #[test]
    fn a_sleep_blocks_in_the_scheduler_and_an_advance_from_a_thread_without_one_wakes_it() {
        static HOOK: Counting = Counting::new();
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let deadline = clock.now() + Duration::from_secs(1);
        let sleeper = clock.clone();
        let slept = thread::spawn(move || {
            let _ = set_scheduler(Some(&HOOK));
            sleeper.sleep_by(deadline);
            sleeper.now()
        });
        let give_up = Instant::now() + Duration::from_secs(10);
        while !HOOK.blocked.load(SeqCst) {
            assert!(Instant::now() < give_up, "the sleep never blocked in the scheduler");
            thread::yield_now();
        }
        clock.advance(Duration::from_millis(999));
        assert_eq!(HOOK.wakes.load(SeqCst), 1, "every advance wakes the kept hook");
        clock.advance(Duration::from_millis(1));
        assert_eq!(slept.join().expect("the sleeper does not panic"), deadline);
        assert_eq!(HOOK.wakes.load(SeqCst), 2);
        clock.advance(Duration::from_secs(1));
        assert_eq!(HOOK.wakes.load(SeqCst), 2, "a hook whose sleeper has left is no longer kept");
    }

    /// Wakes counted per zero-sized scheduler type, and how many of its threads are blocked.
    static WAKES: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
    static BLOCKED: AtomicUsize = AtomicUsize::new(0);

    /// A zero-sized scheduler, one type per `N`: two of them may share an address.
    struct Empty<const N: usize>;

    impl<const N: usize> Scheduler for Empty<N> {
        fn point(&self) {}
        fn block(&self, _: worldports::Timestamp, ready: &dyn Fn() -> bool) {
            BLOCKED.fetch_add(1, SeqCst);
            let give_up = Instant::now() + Duration::from_secs(10);
            while !ready() {
                assert!(Instant::now() < give_up, "blocked in the scheduler, never released");
                thread::yield_now();
            }
        }
        fn advanced(&self, _: worldports::Timestamp) {
            WAKES[N].fetch_add(1, SeqCst);
        }
    }

    #[test]
    fn two_zero_sized_schedulers_at_one_address_are_each_woken() {
        let (a, b): (&'static dyn Scheduler, &'static dyn Scheduler) = (&Empty::<0>, &Empty::<1>);
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let deadline = clock.now() + Duration::from_secs(1);
        let sleepers: Vec<_> = [a, b]
            .into_iter()
            .map(|hook| {
                let sleeper = clock.clone();
                thread::spawn(move || {
                    let _ = set_scheduler(Some(hook));
                    sleeper.sleep_by(deadline);
                })
            })
            .collect();
        let give_up = Instant::now() + Duration::from_secs(10);
        while BLOCKED.load(SeqCst) < 2 {
            assert!(Instant::now() < give_up, "the sleeps never blocked in their schedulers");
            thread::yield_now();
        }
        clock.advance(Duration::from_secs(1));
        for s in sleepers {
            s.join().expect("a sleeper does not panic");
        }
        assert_eq!([WAKES[0].load(SeqCst), WAKES[1].load(SeqCst)], [1, 1], "each kept scheduler is woken, whatever its address");
    }

    #[test]
    fn a_sleep_already_due_passes_through_the_scheduler_and_keeps_nothing() {
        static HOOK: Counting = Counting::new();
        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let sleeper = clock.clone();
        thread::spawn(move || {
            let _ = set_scheduler(Some(&HOOK));
            sleeper.sleep_by(sleeper.now());
        })
        .join()
        .expect("the sleeper does not panic");
        assert!(HOOK.blocked.load(SeqCst), "the wait went through the scheduler");
        clock.advance(Duration::from_secs(1));
        assert_eq!(HOOK.wakes.load(SeqCst), 0);
    }
}
