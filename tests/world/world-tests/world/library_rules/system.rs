//! The rules of the world's own calls beside a library's: a system call's answers, the clock,
//! `parts!`, a hook that calls again, the linked tables, and what a simulator reads.

use super::*;

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_rule_of_the_worlds_own_calls_holds() {
    rule("a system call: refused with a listed failure; any other, and RunThenReport, panic", || {
        let w = observed! { observer: Log::new(|c| if c.entry() == "os.eventfd" { c.refusal("EMFILE") } else { Verdict::Run }) };
        assert_eq!(w.os().eventfd(0, EventfdFlags::empty()).unwrap_err().raw_os_error(), Some(24));
        let w = observed! { observer: Log::new(|c| if c.entry() == "os.eventfd" { Verdict::Refuse(NonZeroI32::MAX) } else { Verdict::Run }) };
        println!(
            "       {}",
            panicked(|| {
                let _ = w.os().eventfd(0, EventfdFlags::empty());
            })
            .unwrap()
        );
        let log = Log::new(|c| Verdict::RunThenReport(c.codes()[0].1));
        let w = observed! { observer: log.clone() };
        println!(
            "       {}",
            panicked(|| {
                let _ = w.os().eventfd(0, EventfdFlags::empty());
            })
            .unwrap()
        );
        assert_eq!(log.take(), ["enter os.eventfd", "leave os.eventfd NotMade"]);
        let w = observed! { observer: Log::new(|_| Verdict::Refuse(EIO)) };
        println!(
            "       {}",
            panicked(|| {
                let _ = w.clock().now();
            })
            .unwrap()
        );
    });
    rule("the clock: told once, a part's own reads are not, an async sleep pairs by number, tick_rate is refused", || {
        type Told = (String, Option<u64>);
        #[derive(Clone, Default)]
        struct Pairs(Arc<Mutex<Vec<Told>>>);
        impl Observer for Pairs {
            fn enter(&self, c: &TypedCall<'_>) -> Verdict {
                if !c.entry().starts_with("clock.") {
                    return Verdict::Run;
                }
                self.0.lock().unwrap().push((format!("enter {}", c.entry()), c.handle()));
                if c.entry() == "clock.tick_rate" { c.refusal("EOPNOTSUPP") } else { Verdict::Run }
            }
            fn leave(&self, c: &TypedCall<'_>, _: Ended) {
                if c.entry().starts_with("clock.") {
                    self.0.lock().unwrap().push((format!("leave {}", c.entry()), c.handle()))
                }
            }
        }
        let pairs = Pairs::default();
        let w = observed! { observer: pairs.clone() };
        let t = w.clock().now();
        let fd = w.os().eventfd(0, EventfdFlags::empty()).unwrap();
        let _ = w.os().eventfd_read_by(&fd, t + Duration::from_millis(5));
        let m = w.threads().mutex(0);
        let g = w.threads().lock(&m);
        let _ = w.threads().lock_by(&m, t + Duration::from_millis(9));
        drop(g);
        assert_eq!(pairs.0.lock().unwrap().len(), 2, "only the program's own read");
        pairs.0.lock().unwrap().clear();
        let (mut a, b) = (Box::pin(w.clock().sleep_by_async(t + Duration::from_secs(9))), w.clock().sleep_by_async(t));
        let _ = a.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        drop(a);
        drop(b);
        let p = pairs.0.lock().unwrap().clone();
        assert!(p[0].1 == p[2].1 && p[1].1 == p[3].1 && p[0].1 != p[1].1 && p[0].1.is_some(), "{p:?}");
        let refused = w.clock().tick_rate().unwrap_err();
        assert_eq!(refused.to_string(), "the call was refused with code 95");
    });
    rule("the clock at a site", || {
        let log = Log::new(run_all);
        told::go(&observed! { observer: log.clone() });
        assert_eq!(
            log.take(),
            [
                "site quotes.look",
                "enter clock.now",
                "leave clock.now Ok",
                "left site",
                "site quotes.nap",
                "enter clock.sleep_by_async",
                "left site",
                "leave clock.sleep_by_async Ok"
            ]
        );
    });
    rule("parts! { kernel: }: fills each part not given, and is told of whichever clock", || {
        let log = Log::new(run_all);
        let w = parts! { kernel: Observed::new(log.clone()) };
        w.os().getpid();
        w.clock().now();
        assert_eq!(log.take().len(), 4);
        let w = parts! { kernel: Observed::new(log.clone()), clock: ManualClock::at("2026-12-16T14:30:00Z") };
        w.os().getpid();
        w.clock().now();
        w.call::<start>(1).run(|| ());
        assert_eq!(
            log.take(),
            [
                "enter os.getpid",
                "leave os.getpid Ok",
                "enter clock.now",
                "leave clock.now Ok",
                "enter ibverbs.start",
                "leave ibverbs.start Ok"
            ]
        );
        let clock: ManualClock = parts! { clock: ManualClock::at("2026-12-16T14:30:00Z") }.clock();
        assert_eq!(clock.now(), worldports::Timestamp::ZERO, "no kernel: the clock as it was given");
        let w = parts! { kernel: Observed::new(log.clone()), os: LibcOs::with_kernel(SystemClock, worldports_host::Linux) };
        w.os().getpid();
        assert_eq!(log.take(), [""; 0], "a part given by hand has its own kernel");
        let w = parts! { kernel: DeviceLinux::on(worldports::DeviceFloor::BLUEFIELD) };
        w.call::<start>(1).run(|| ());
        assert!(w.os().getpid().as_raw() > 0);
    });
    rule("one call is told one line: the program's", || {
        #[derive(Clone, Default)]
        struct Lines(Arc<Mutex<Vec<u32>>>);
        impl Observer for Lines {
            #[track_caller]
            fn enter(&self, _: &TypedCall<'_>) -> Verdict {
                self.0.lock().unwrap().push(Location::caller().line());
                Verdict::Run
            }
        }
        let lines = Lines::default();
        let w = observed! { observer: lines.clone() };
        let q = Queue::open(w.clone(), 7);
        let first = line!();
        q.post(1).unwrap();
        let _ = w.clock().now();
        w.os().getpid();
        assert_eq!(*lines.0.lock().unwrap(), [first + 1, first + 2, first + 3]);
    });
    rule("an observer that does file work in leave: errno is the call's", || {
        let w = observed! { observer: Files };
        set_errno(0);
        let p = w.call::<create_qp>(()).run(|| {
            set_errno(11);
            ptr::null_mut()
        });
        assert_eq!((p.is_null(), errno()), (true, 11));
        let n = w.call::<reg_read>(PortQueue(1, 2)).run(|| {
            set_errno(0);
            8
        });
        assert_eq!((n, errno()), (8, 0));
    });
    rule("a hook may call the library again", || {
        let again = Reenters {
            w: Arc::default(),
            depth: Arc::default(),
        };
        let w = observed! { observer: again.clone() };
        let q = Arc::new(Mutex::new(0));
        let (w2, q2) = (w.clone(), q.clone());
        *again.w.lock().unwrap() = Some(Box::new(move || {
            Queue::open(w2.clone(), 7).post(9).unwrap();
            *q2.lock().unwrap() += 1;
        }));
        let queue = Queue::open(w, 7);
        queue.post(1).unwrap();
        assert_eq!((*q.lock().unwrap(), queue.sent.get(), again.depth.load(Relaxed)), (1, 1, 2));
    });
    rule("leave panics after a creating call; the closure recorded the answer", || {
        #[derive(Clone)]
        struct Breaks;
        impl Observer for Breaks {
            fn leave(&self, _: &TypedCall<'_>, _: Ended) {
                panic!("the observer panics in leave")
            }
        }
        let made = Cell::new(0);
        let w = observed! { observer: Breaks };
        assert!(
            panicked(|| {
                w.call::<create_qp>(()).run(|| {
                    made.set(0x1000);
                    0x1000 as *mut c_void
                });
            })
            .is_some()
        );
        assert_eq!(made.get(), 0x1000);
    });
    rule("an entry that lends its answer", || {
        let buf = [1, 2, 3];
        let got: &[u8] = observed! { observer: Log::new(run_all) }.call::<poll>(7).run(|| &buf[..]);
        assert_eq!((got, inner::ROWS), (&buf[..], 1));
    });
    rule("the conventions read back their codes; a count that cannot says so", || {
        conformance::library_codes::<post_send>(&ByCode).unwrap();
        conformance::library_codes::<poll_cq>(&NegatedErrno).unwrap();
        conformance::library_codes::<create_qp>(&NullErrno).unwrap();
        conformance::library_codes::<reg_read>(&MinusOneErrno).unwrap();
        conformance::library_codes::<burst>(&SentNone).unwrap();
        let w = observed! { observer: Log::new(|c| c.refusal("no reason")) };
        assert!(w.call::<create_qp>(()).run(|| unreachable!()).is_null());
        assert_eq!(errno(), 0);
    });
    rule("library_calls!: the linked rows", || {
        let rows: Vec<_> = LibraryCalls::linked()
            .iter()
            .flat_map(|t| t.rows())
            .map(|r| format!("{} {:?} {:?} {}", r.entry(), r.file(), r.codes().iter().map(|c| c.0).collect::<Vec<_>>(), r.moves_ownership()))
            .collect();
        assert!(
            rows.contains(&"ibverbs.post_send Some(\"libibverbs.so.1\") [\"ENOMEM\"] true".to_owned()) && rows.contains(&"ibverbs.start None [] false".to_owned()),
            "{rows:#?}"
        );
    });
    rule("sites!: the linked rows", || {
        assert!(Sites::linked().iter().any(|t| t.rows() == [("quotes.publish", "ibverbs.post_send")]))
    });
    rule("Host: no call is told, and file work is real", || {
        let q = Queue::open(Host, 7);
        q.post(1).unwrap();
        publish::go(&q).unwrap();
        let _ = Host.fs().read(Path::new("/etc/hostname"));
        Host.threads().idle_hint();
    });
    rule("for a simulator: `of` describes a library call as `PreparedCall` does", || {
        #[derive(Clone, Default)]
        struct Facts(Arc<Mutex<Vec<String>>>);
        impl Observer for Facts {
            fn enter(&self, c: &TypedCall<'_>) -> Verdict {
                self.0.lock().unwrap().push(facts(c));
                Verdict::Run
            }
        }
        fn facts(c: &TypedCall<'_>) -> String {
            format!(
                "{} {:?} {:?} {} {} {} {} {} {c}",
                c.entry(),
                c.handle(),
                c.codes(),
                c.refusable(),
                c.must_run(),
                c.nests(),
                c.may_wait(),
                c.moves_ownership()
            ) + &c.is_scheduling_point().to_string()
        }
        let told = Facts::default();
        let w = observed! { observer: told.clone() };
        w.call::<reg_read>(PortQueue(1, 2)).args(format_args!("0x10")).run(|| 0);
        w.call::<start>(3).run(|| ());
        assert_eq!(
            *told.0.lock().unwrap(),
            [
                facts(&TypedCall::of::<reg_read>(PortQueue(1, 2), &|f| f.write_str("0x10"))),
                facts(&TypedCall::of::<start>(3, &|_| Ok(())))
            ]
        );
    });
    rule("for a simulator: `system` describes the contract's own call; one that cannot fail is not refusable", || {
        let now = TypedCall::system::<worldports::clock_calls::Now>(&|_| Ok(()));
        assert!(!now.refusable() && !now.allows(Verdict::Refuse(ENOMEM)) && !now.may_wait());
        assert!(TypedCall::system::<worldports::clock_calls::SleepBy>(&|_| Ok(())).may_wait() && TypedCall::system::<worldports::clock_calls::TickRate>(&|_| Ok(())).refusable());
    });
    rule("the scheduling points are the waits, the locks and the calls that hand a thread on", || {
        use worldports::*;
        macro_rules! point { ($($c:ty),* => $want:literal) => { $(assert_eq!(TypedCall::system::<$c>(&|_| Ok(())).is_scheduling_point(), $want, "{}", <$c as Call>::ENTRY);)* } }
        point!(threads_calls::Spawn, threads_calls::Unpark, threads_calls::YieldNow, threads_calls::Lock, threads_calls::LockBy, clock_calls::Now, clock_calls::Ticks, clock_calls::TicksOrdered, clock_calls::SleepBy, os_calls::FutexWaitBy, os_calls::FutexWake, os_calls::SpinUntilBy, os_calls::EventfdRead, os_calls::RingTakeSlot, os_calls::RingNext, net_calls::Send, net_calls::RecvBy, net_calls::ResolveBy, processes_calls::Wait, signals_calls::Recv => true);
        point!(clock_calls::TickRate, fs_calls::SyncAll, fs_calls::ReadAtWith, os_calls::Munmap, os_calls::Getpid, os_calls::RingSubmit, net_calls::SocketOf, net_calls::TcpSocket, random_calls::Fill, loader_calls::Open => false);
        assert!(TypedCall::of::<post_send>(7, &|_| Ok(())).is_scheduling_point());
    });
    rule("a scheduler is told a sleeper's deadline, and the time a hand-moved clock moved to", || {
        static TO: AtomicU64 = AtomicU64::new(0);
        static DUE: AtomicU64 = AtomicU64::new(0);
        struct Hook;
        impl worldports::Scheduler for Hook {
            fn point(&self) {}
            fn advanced(&self, to: worldports::Timestamp) {
                TO.store(u64::try_from(to.saturating_since(worldports::Timestamp::ZERO).as_millis()).unwrap(), Relaxed)
            }
            fn block(&self, until: worldports::Timestamp, ready: &dyn Fn() -> bool) {
                DUE.store(u64::try_from(until.saturating_since(worldports::Timestamp::ZERO).as_millis()).unwrap(), Relaxed);
                while !ready() {
                    thread::yield_now()
                }
            }
        }
        let clock = ManualClock::at("2026-12-16T14:30:00Z");
        let (c, due) = (clock.clone(), clock.now() + Duration::from_millis(30));
        let sleeper = thread::spawn(move || {
            worldports::set_scheduler(Some(&Hook));
            c.sleep_by(due);
        });
        while !sleeper.is_finished() {
            clock.advance(Duration::from_millis(1));
            thread::sleep(Duration::from_millis(1));
        }
        sleeper.join().unwrap();
        assert!(TO.load(Relaxed) >= 29);
        assert_eq!(DUE.load(Relaxed), 30);
    });
    rule("a thread the world did not start reaches the observer", || {
        let log = Log::new(run_all);
        let w = observed! { observer: log.clone() };
        thread::spawn(move || w.call::<start>(1).run(|| ())).join().unwrap();
        assert_eq!(log.take().len(), 2);
    });
    none_broken();
}
