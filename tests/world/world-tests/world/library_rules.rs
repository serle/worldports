//! The rules of a library's calls that a program can test, one check each: what a call is told
//! as, what it may be answered, how its answer is read, and what a simulator reads of it. The
//! conformance cases do the sequence of hooks; the rest is here.
//!
//! Doors: `WorldExt::call`, `PreparedCall`, `TypedCall`, `CallFacts`, `Convention`, `Handle`,
//! `library_calls!`, `sites!`, `observed!`, `parts!`.
#![expect(non_camel_case_types, reason = "an entry is named as the C function it declares")]
use std::{
    cell::Cell,
    convert::Infallible,
    ffi::{c_int, c_void},
    fs,
    future::Future,
    io,
    marker::PhantomData,
    mem,
    num::NonZeroI32,
    panic::{AssertUnwindSafe, Location, catch_unwind},
    path::Path,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Waker},
    thread,
    time::Duration,
};
use worldports::{
    ByCode, Call, CallEnd, CannotFail, Convention, EventfdFlags, Handle, LibraryCall, LibraryCalls, MinusOneErrno, NO_CODE, NegatedErrno, NullErrno, PreparedCall, Reach, Site, Sites, Verdict,
    conformance, errno, prelude::*, set_errno,
};
use worldports_host::{DeviceLinux, Ended, Host, Kernel, LibcOs, ManualClock, Observed, Observer, RawCall, SiteObserver, SystemClock, TypedCall, observed, parts};

const ENOMEM: NonZeroI32 = NonZeroI32::new(12).unwrap();
const EIO: NonZeroI32 = NonZeroI32::new(5).unwrap();
macro_rules! entry {
    ($n:ident, $e:literal, $h:ty, $r:ty, $f:ty, $codes:expr, $own:literal) => {
        pub enum $n {}
        impl Call for $n {
            const ENTRY: &'static str = $e;
        }
        impl LibraryCall for $n {
            type Handle = $h;
            type Returned = $r;
            type Fails = $f;
            const CODES: &'static [(&'static str, NonZeroI32)] = $codes;
            const MAY_WAIT: bool = false;
            const MOVES_OWNERSHIP: bool = $own;
        }
    };
}
const NOMEM: &[(&str, NonZeroI32)] = &[("ENOMEM", ENOMEM)];
entry!(post_send, "ibverbs.post_send", u64, c_int, ByCode, NOMEM, true);
entry!(poll_cq, "ibverbs.poll_cq", u32, c_int, NegatedErrno, &[("poll failed", NO_CODE), ("EIO", EIO)], false);
entry!(create_qp, "ibverbs.create_qp", (), *mut c_void, NullErrno, &[("ENOMEM", ENOMEM), ("no reason", NO_CODE)], true);
entry!(reg_read, "ibverbs.reg_read", PortQueue, isize, MinusOneErrno, &[("EIO", EIO)], false);
entry!(query_port, "ibverbs.query_port", u64, c_int, ByCode, &[], false);
entry!(start, "ibverbs.start", u16, (), CannotFail, &[], false);
entry!(burst, "ibverbs.burst", u16, u16, SentNone, &[("ring full", NO_CODE)], false);
/// Counts 0 for "none sent", which is also a true answer.
#[derive(Default)]
pub struct SentNone;
impl worldports::Stateless for SentNone {}
impl Convention<u16> for SentNone {
    const READS_BACK: bool = false;
    fn fail(&self, _: NonZeroI32) -> u16 {
        0
    }
    fn code(&self, _: &u16) -> Option<NonZeroI32> {
        None
    }
}
/// A handle of the library's own: a port and a queue together.
#[derive(Clone, Copy)]
pub struct PortQueue(u16, u16);
impl Handle for PortQueue {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(u64::from(self.0) << 16 | u64::from(self.1))
    }
}
/// An entry that lends its answer.
pub struct poll<'a>(PhantomData<&'a ()>, Infallible);
impl Call for poll<'_> {
    const ENTRY: &'static str = "card.poll";
}
impl<'a> LibraryCall for poll<'a> {
    type Handle = u64;
    type Returned = &'a [u8];
    type Fails = CannotFail;
    const CODES: &'static [(&'static str, NonZeroI32)] = &[];
    const MAY_WAIT: bool = false;
    const MOVES_OWNERSHIP: bool = true;
}
worldports::library_calls! { "libibverbs.so.1": [post_send, poll_cq, create_qp, reg_read, query_port], none: [start, burst] }
mod system;

mod rdma {
    pub use super::post_send;
}

mod inner {
    use super::poll;
    worldports::library_calls! { none: [poll] }
    pub const ROWS: usize = library_calls::TABLE.rows().len();
}

/// A queue of the library's, whose post is a world call.
struct Queue<W: World> {
    w: W,
    qp: u64,
    sent: Cell<u32>,
}
struct AtQueue<'q, W: World, C: Call> {
    queue: &'q Queue<W>,
    site: Site<C>,
}
impl<W: World> Queue<W> {
    fn open(w: W, qp: u64) -> Self {
        Self { w, qp, sent: Cell::new(0) }
    }
    fn number(&self) -> u64 {
        self.qp
    }
    fn at<C: Call>(&self, site: Site<C>) -> AtQueue<'_, W, C> {
        AtQueue { queue: self, site }
    }
    #[track_caller]
    fn post(&self, wr: u32) -> io::Result<()> {
        self.make_post(self.w.call(self.qp), wr)
    }
    #[inline(always)]
    #[track_caller]
    fn make_post(&self, call: PreparedCall<'_, W, post_send>, wr: u32) -> io::Result<()> {
        match call.args(format_args!("{wr}")).run(
            #[inline(always)]
            || {
                self.sent.set(self.sent.get() + 1);
                0
            },
        ) {
            0 => Ok(()),
            c => Err(io::Error::from_raw_os_error(c)),
        }
    }
}
impl<W: World> AtQueue<'_, W, post_send> {
    #[track_caller]
    fn post(self, wr: u32) -> io::Result<()> {
        self.queue.make_post(self.queue.w.at(self.site).call(self.queue.qp), wr)
    }
}
/// `super` in a table names the module the table is written in, in the dotted form and in a
/// path written out.
mod republish {
    worldports::sites! { requotes.dotted: super.post_send, requotes.written: call(super::post_send) }

    #[test]
    fn super_names_the_module_the_table_is_written_in() {
        assert_eq!(sites::TABLE.rows(), [("requotes.dotted", "ibverbs.post_send"), ("requotes.written", "ibverbs.post_send")]);
    }
}
mod publish {
    worldports::sites! { quotes.publish: rdma.post_send }
    use super::*;
    pub fn go<W: World>(q: &Queue<W>) -> io::Result<()> {
        q.at(sites::PUBLISH).post(2)
    }
}
mod told {
    worldports::sites! { quotes.look: clock.now, quotes.nap: clock.sleep_by_async }
    use super::*;
    pub fn go<W: World>(w: &W) {
        let t = w.at(sites::LOOK).now();
        drop(w.at(sites::NAP).sleep_by_async(t));
    }
}

/// Writes each step down; answers with `answer`.
#[derive(Clone)]
struct Log {
    steps: Arc<Mutex<Vec<String>>>,
    answer: fn(&TypedCall<'_>) -> Verdict,
}
impl Log {
    fn new(answer: fn(&TypedCall<'_>) -> Verdict) -> Self {
        Self { steps: Arc::default(), answer }
    }
    fn take(&self) -> Vec<String> {
        mem::take(&mut self.steps.lock().unwrap())
    }
    fn push(&self, s: String) {
        self.steps.lock().unwrap().push(s)
    }
}
impl Observer for Log {
    #[track_caller]
    fn enter(&self, c: &TypedCall<'_>) -> Verdict {
        self.push(format!("enter {}", c.entry()));
        (self.answer)(c)
    }
    fn leave(&self, c: &TypedCall<'_>, end: Ended) {
        self.push(format!("leave {} {end:?}", c.entry()))
    }
    fn enter_site(&self, s: &'static str, _: &'static str) {
        self.push(format!("site {s}"))
    }
    fn leave_site(&self) {
        self.push("left site".into())
    }
}
fn run_all(_: &TypedCall<'_>) -> Verdict {
    Verdict::Run
}
fn panicked(f: impl FnOnce()) -> Option<String> {
    catch_unwind(AssertUnwindSafe(f)).err().map(|p| conformance::panic_text(&*p))
}
static BROKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Fails the test with every rule that broke.
fn none_broken() {
    let broken = BROKEN.lock().expect("never poisoned");
    assert!(broken.is_empty(), "{broken:#?}");
}
/// Runs the check of one rule, and keeps its name and panic if it fails.
fn rule(name: &str, check: impl FnOnce()) {
    if let Some(why) = panicked(check) {
        BROKEN.lock().expect("never poisoned").push(format!("{name}: {why}"));
    }
}

/// Refuses the second post on one queue.
#[derive(Default)]
struct RefuseSecond {
    queue: AtomicU64,
    posts: AtomicU32,
}
impl Observer for RefuseSecond {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        let ours = call.is::<post_send>() && call.handle() == Some(self.queue.load(Relaxed));
        if !ours || self.posts.fetch_add(1, Relaxed) != 1 {
            return Verdict::Run;
        }
        call.refusal("ENOMEM")
    }
}
/// What a hook calls once.
type Again = Box<dyn Fn() + Send>;
/// Calls the library again from inside the hook, once.
#[derive(Clone)]
struct Reenters {
    w: Arc<Mutex<Option<Again>>>,
    depth: Arc<AtomicU32>,
}
impl Observer for Reenters {
    fn leave(&self, c: &TypedCall<'_>, _: Ended) {
        if c.entry() == "ibverbs.post_send" && self.depth.fetch_add(1, Relaxed) == 0 {
            let again = self.w.lock().unwrap().take().unwrap();
            again()
        }
    }
}
/// Does file work in its leave, which writes `errno`.
#[derive(Clone)]
struct Files;
impl Observer for Files {
    fn leave(&self, _: &TypedCall<'_>, _: Ended) {
        let _ = fs::read("/nonexistent/journal");
        assert_eq!(errno(), 2)
    }
    fn leave_site(&self) {
        let _ = fs::read("/nonexistent/journal");
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn every_rule_a_program_can_test_holds() {
    rule("the second post on one queue is refused", || {
        let second = Arc::new(RefuseSecond::default());
        let w = observed! { observer: second.clone() };
        let (queue, other) = (Queue::open(w.clone(), 7), Queue::open(w, 8));
        second.queue.store(queue.number(), Relaxed);
        other.post(0).unwrap();
        queue.post(1).unwrap();
        assert_eq!(queue.post(2).unwrap_err().raw_os_error(), Some(12));
        queue.post(3).unwrap();
        assert_eq!(queue.sent.get(), 2);
    });
    rule("refusal(name): no such failure panics, naming the entry", || {
        let w = observed! { observer: Log::new(|c| c.refusal("EAGAIN")) };
        assert_eq!(
            panicked(|| {
                let _ = Queue::open(w, 7).post(1);
            })
            .unwrap(),
            "`ibverbs.post_send` has no failure `EAGAIN`; its failures: ENOMEM (12)"
        );
    });
    rule(
        "a verdict written by hand for a call that must run: the call is made and left as it ended, then the panic; none while unwinding",
        || {
            let made = Cell::new(0);
            let again = || {
                made.set(made.get() + 1);
                5
            };
            for verdict in [|_: &TypedCall<'_>| Verdict::Refuse(ENOMEM), |_: &TypedCall<'_>| Verdict::RunThenReport(ENOMEM)] {
                let log = Log::new(verdict);
                let w = observed! { observer: log.clone() };
                made.set(0);
                assert_eq!(
                    panicked(|| {
                        w.call::<post_send>(7).run_always(again);
                    })
                    .unwrap(),
                    "`ibverbs.post_send` is made whatever is answered: it cannot be refused; ask `call.refusable()`"
                );
                assert_eq!(made.get(), 1);
                let steps = log.steps.lock().unwrap().clone();
                assert_eq!(steps.iter().filter(|s| s.contains("leave")).count(), 1, "{steps:?}");
                struct Frees<F: Fn()>(F);
                impl<F: Fn()> Drop for Frees<F> {
                    fn drop(&mut self) {
                        (self.0)()
                    }
                }
                assert_eq!(
                    panicked(|| {
                        let _frees = Frees(|| {
                            w.call::<post_send>(7).run_always(again);
                        });
                        panic!("the program panics")
                    })
                    .unwrap(),
                    "the program panics"
                );
                assert_eq!(made.get(), 2);
            }
        },
    );
    rule("failure(&answer) reads with the entry's own convention; a refused call never reads as a success", || {
        let w = observed! { observer: Log::new(|c| c.refusal(c.codes()[0].0)) };
        assert_eq!(post_send::failure(&w.call::<post_send>(7).run(|| 0)), Some(ENOMEM));
        assert_eq!(post_send::failure(&0), None);
        assert_eq!(poll_cq::failure(&w.call::<poll_cq>(7).run(|| 3)), Some(NO_CODE));
        assert_eq!(poll_cq::failure(&3), None);
        assert_eq!(create_qp::failure(&w.call::<create_qp>(()).run(ptr::null_mut)), Some(ENOMEM));
    });
    rule("a call that can fail and lists no CODES is told as failed, is not refusable, and a refusal of it panics", || {
        let log = Log::new(|c| {
            assert!(!c.refusable() && !c.allows(Verdict::Refuse(ENOMEM)));
            Verdict::Run
        });
        let w = observed! { observer: log.clone() };
        assert_eq!(query_port::failure(&w.call::<query_port>(7).run(|| 22)), NonZeroI32::new(22));
        let steps = log.steps.lock().unwrap().clone();
        assert!(steps.iter().any(|s| s.contains("22")), "{steps:?}");
        let w = observed! { observer: Log::new(|_| Verdict::Refuse(ENOMEM)) };
        let made = Cell::new(0);
        assert!(
            panicked(|| {
                w.call::<query_port>(7).run(|| {
                    made.set(1);
                    0
                });
            })
            .unwrap()
            .contains("cannot be answered with a failure")
        );
        assert_eq!(made.get(), 0);
    });
    rule(
        "refusal(name) of a call that must run: panics, and the call is made; on a thread already unwinding it answers Run",
        || {
            let made = Cell::new(0);
            let w = observed! { observer: Log::new(|c| c.refusal("ENOMEM")) };
            let again = || {
                made.set(made.get() + 1);
                0
            };
            assert_eq!(
                panicked(|| {
                    w.call::<post_send>(7).run_always(again);
                })
                .unwrap(),
                "`ibverbs.post_send` is made whatever is answered: it cannot be refused; ask `call.refusable()`"
            );
            assert_eq!(made.get(), 1);
            struct Frees<F: Fn()>(F);
            impl<F: Fn()> Drop for Frees<F> {
                fn drop(&mut self) {
                    (self.0)()
                }
            }
            assert_eq!(
                panicked(|| {
                    let _frees = Frees(|| {
                        w.call::<post_send>(7).run_always(again);
                    });
                    panic!("the program panics")
                })
                .unwrap(),
                "the program panics"
            );
            assert_eq!(made.get(), 2);
            let w = observed! { observer: Log::new(|c| c.refusal("EIO")) };
            assert_eq!(
                panicked(|| {
                    w.call::<start>(7).run(|| ());
                })
                .unwrap(),
                "`ibverbs.start` has no failure `EIO`; its failures: none"
            );
        },
    );
    rule(
        "a verdict the call does not allow, on a thread already unwinding: the call is made, library call and system call alike",
        || {
            struct Frees<F: Fn()>(F);
            impl<F: Fn()> Drop for Frees<F> {
                fn drop(&mut self) {
                    (self.0)()
                }
            }
            let answers: [fn(&TypedCall<'_>) -> Verdict; 2] = [|_| Verdict::Refuse(EIO), |_| Verdict::RunThenReport(EIO)];
            for answer in answers {
                let (made, pid) = (Cell::new(0), Cell::new(None));
                let w = observed! { observer: Log::new(answer) };
                let text = panicked(|| {
                    let _frees = Frees(|| {
                        w.call::<start>(7).run(|| made.set(made.get() + 1));
                        pid.set(Some(w.os().getpid()));
                    });
                    panic!("the program panics")
                });
                assert_eq!(text.unwrap(), "the program panics");
                assert_eq!((made.get(), pid.get()), (1, Some(Host.os().getpid())));
            }
        },
    );
    rule("enters: every answer of a call that goes on, and nothing else", || {
        let no = Verdict::Refuse(ENOMEM);
        let call = TypedCall::of::<post_send>(7, &|_| Ok(()));
        assert!(call.enters(Verdict::Run) && call.enters(Verdict::RunThenReport(ENOMEM)) && !call.enters(no) && !call.enters(Verdict::Refuse(EIO)) && call.always().enters(no));
    });
    rule("site(): a call's own label, for a library's call and a system call, at enter and at leave", || {
        mod s {
            worldports::sites! { quotes.count: os.getpid, quotes.send: call(crate::library_rules::post_send) }
            pub const PID: worldports::Site<worldports::os_calls::Getpid> = sites::COUNT;
            pub const SEND: worldports::Site<crate::library_rules::post_send> = sites::SEND;
        }
        #[derive(Default)]
        struct At(Mutex<Vec<String>>);
        impl Observer for At {
            fn enter(&self, c: &TypedCall<'_>) -> Verdict {
                self.0.lock().unwrap().push(format!("{} {:?}", c.entry(), c.site()));
                Verdict::Run
            }
            fn leave(&self, c: &TypedCall<'_>, _: Ended) {
                self.0.lock().unwrap().push(format!("left {} {:?}", c.entry(), c.site()));
            }
        }
        let at = Arc::new(At::default());
        let w = observed! { observer: at.clone() };
        w.at(s::PID).getpid();
        w.os().getpid();
        w.at(s::SEND).call(7).run(|| {
            w.os().getpid();
            w.call::<post_send>(8).run(|| 0)
        });
        assert_eq!(
            *at.0.lock().unwrap(),
            [
                "os.getpid Some(\"quotes.count\")",
                "left os.getpid Some(\"quotes.count\")",
                "os.getpid None",
                "left os.getpid None",
                "ibverbs.post_send Some(\"quotes.send\")",
                "os.getpid None",
                "left os.getpid None",
                "ibverbs.post_send None",
                "left ibverbs.post_send None",
                "left ibverbs.post_send Some(\"quotes.send\")"
            ]
        );
    });
    rule("the failure is worked out once: an observer inside a wrapper is told the same code", || {
        #[derive(Clone)]
        struct Journal<K>(K);
        impl<K: Kernel> SiteObserver for Journal<K> {
            fn enter_call(&self, c: &TypedCall<'_>) -> Verdict {
                self.0.enter_call(c)
            }
            fn leave_call(&self, c: &TypedCall<'_>, e: CallEnd<'_>) {
                let kept = errno();
                assert_eq!(e.failure().unwrap().get(), 11);
                let _ = fs::read("/nonexistent");
                self.0.leave_call(c, e);
                set_errno(kept)
            }
        }
        // SAFETY: every call is the inner kernel's.
        unsafe impl<K: Kernel> Kernel for Journal<K> {
            const REACH: Reach = K::REACH;
            fn admits_real(&self, c: RawCall) -> bool {
                self.0.admits_real(c)
            }
        }
        let log = Log::new(run_all);
        let w = parts! { kernel: Journal(Observed::new(log.clone())) };
        assert!(
            w.call::<create_qp>(())
                .run(|| {
                    set_errno(11);
                    ptr::null_mut()
                })
                .is_null()
        );
        assert_eq!((errno(), log.take().pop().unwrap().as_str()), (11, "leave ibverbs.create_qp Failed(11)"));
    });
    rule("for a simulator: the end of a call nobody announced", || {
        let end = CallEnd::returned::<poll_cq>(&NegatedErrno, &-5);
        set_errno(1);
        assert_eq!((end.failure(), end.made(), end.unwound()), (Some(EIO), true, false));
        assert_eq!(CallEnd::returned::<poll_cq>(&NegatedErrno, &3).failure(), None);
        assert!(CallEnd::panicked().unwound() && !CallEnd::not_made().made());
    });
    rule("for a simulator: the facts of worldports' own calls, by name", || {
        let names = |e: &str| worldports::CallFacts::system(e).map(|f| f.codes.iter().map(|c| c.0).collect::<Vec<_>>());
        assert_eq!((names("clock.tick_rate"), names("clock.now"), names("fs.sync_al")), (Some(vec!["EOPNOTSUPP"]), Some(vec![]), None));
        assert!(names("fs.sync_all").unwrap().contains(&"EIO"));
    });
    rule("handles: a descriptor, an index, a NonNull", || {
        let mut x = 5_u8;
        let p = NonNull::from(&mut x);
        assert_eq!(
            (3_i32.number(), (-1_i32).number(), 9_usize.number(), p.number()),
            (Some(3), Some(0xffff_ffff), Some(9), Some(p.as_ptr().addr() as u64))
        );
    });
    rule("a labelled device call is told with its site", || {
        let log = Log::new(run_all);
        publish::go(&Queue::open(observed! { observer: log.clone() }, 7)).unwrap();
        assert_eq!(log.take(), ["site quotes.publish", "enter ibverbs.post_send", "leave ibverbs.post_send Ok", "left site"]);
    });
    rule("allows, refusable, codes, must_run, nests: library, system and clock calls", || {
        #[derive(Clone, Default)]
        struct Facts(Arc<Mutex<Vec<String>>>);
        impl Observer for Facts {
            fn enter(&self, c: &TypedCall<'_>) -> Verdict {
                let first = c.codes().first().map_or(EIO, |(_, code)| *code);
                self.0.lock().unwrap().push(format!(
                    "{} refusable {} codes {} refuse {} then_report {} must_run {} nests {} waits {} moves {}",
                    c.entry(),
                    c.refusable(),
                    c.codes().len(),
                    c.allows(Verdict::Refuse(first)),
                    c.allows(Verdict::RunThenReport(first)),
                    c.must_run(),
                    c.nests(),
                    c.may_wait(),
                    c.moves_ownership()
                ));
                assert!(c.allows(Verdict::Run) && !c.allows(Verdict::Refuse(NonZeroI32::MIN)));
                Verdict::Run
            }
        }
        let facts = Facts::default();
        let w = observed! { observer: facts.clone(), clock: ManualClock::at("2026-12-16T14:30:00Z") };
        w.call::<post_send>(7).run(|| 0);
        w.call::<poll_cq>(7).run(|| 0);
        w.call::<poll_cq>(7).run_always(|| 0);
        w.call::<start>(7).run(|| ());
        let t = w.clock().now();
        w.clock().sleep_by(t);
        drop(w.clock().sleep_by_async(t));
        let _ = w.clock().tick_rate();
        let m = w.os().mmap_anon(4096, worldports::Prot::READ, worldports::MapFlags::PRIVATE).unwrap();
        let _ = w.os().munmap(m, 0..4096);
        w.os().getpid();
        let want = [
            "ibverbs.post_send refusable true codes 1 refuse true then_report false must_run false nests true waits false moves true",
            "ibverbs.poll_cq refusable true codes 2 refuse true then_report true must_run false nests true waits false moves false",
            "ibverbs.poll_cq refusable false codes 2 refuse false then_report false must_run true nests true waits false moves false",
            "ibverbs.start refusable false codes 0 refuse false then_report false must_run false nests true waits false moves false",
            "clock.now refusable false codes 0 refuse false then_report false must_run false nests true waits false moves false",
            "clock.sleep_by refusable false codes 0 refuse false then_report false must_run false nests true waits true moves false",
            "clock.sleep_by_async refusable false codes 0 refuse false then_report false must_run false nests false waits true moves false",
            "clock.tick_rate refusable true codes 1 refuse true then_report false must_run false nests true waits false moves false",
            "os.mmap_anon refusable true codes 5 refuse true then_report false must_run false nests true waits false moves true",
            "os.munmap refusable true codes 2 refuse true then_report false must_run false nests true waits false moves true",
            "os.getpid refusable false codes 0 refuse false then_report false must_run false nests true waits false moves false",
        ];
        assert_eq!(*facts.0.lock().unwrap(), want);
    });
    none_broken();
}
