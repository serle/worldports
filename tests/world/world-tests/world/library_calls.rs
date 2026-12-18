//! Library calls: the suite's cases on `Host` and on `observed!`'s world, and refused by a world
//! that drops the hooks; the check of a wrapping kernel, against wrong ones; and what a test and a
//! library's wrapper rest on: refusals that cannot pass unseen, and answers read one way.
//!
//! Doors: `WorldExt::call`, `PreparedCall::run`, `PreparedCall::run_always`,
//! `LibraryCallExt::failure`, `TypedCall::refusal`, `observed!`, `conformance::forwards`.

use core::{any::Any, cell::Cell, ffi::c_int, num::NonZeroI32, time::Duration};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    thread,
};

use worldports::{
    ByCode, Call, CallEnd, Code, LibraryCall, LibraryCallExt, NO_CODE, NegatedErrno, Reach, Verdict, WorldExt,
    conformance::{self, Answer, ObservedRun, Program, RunEnd, Step, panic_text},
    errno, set_errno,
};
use worldports_host::{
    Ended, Kernel, Observer, RawCall, SiteObserver, TypedCall,
    conformance::{HostRun, PartsRun, forwards},
    observed,
};

const ENOMEM: NonZeroI32 = NonZeroI32::new(12).unwrap();

macro_rules! entry {
    ($name:ident, $entry:literal, $fails:ty, $codes:expr) => {
        enum $name {}
        impl Call for $name {
            const ENTRY: &'static str = $entry;
        }
        impl LibraryCall for $name {
            type Handle = u64;
            type Returned = c_int;
            type Fails = $fails;
            const CODES: &'static [Code] = $codes;
            const MAY_WAIT: bool = false;
            const MOVES_OWNERSHIP: bool = true;
        }
    };
}
entry!(PostSend, "card.post_send", ByCode, &[("ENOMEM", ENOMEM)]);
entry!(PollCq, "card.poll_cq", NegatedErrno, &[("poll failed", NO_CODE)]);
// It can fail, and lists no failure a test may ask for.
entry!(QueryPort, "card.query_port", ByCode, &[]);

/// Answers every call with `answer`, and keeps how each ended.
struct Answers {
    answer: fn(&TypedCall<'_>) -> Verdict,
    ended: Mutex<Vec<Ended>>,
}
impl Answers {
    fn new(answer: fn(&TypedCall<'_>) -> Verdict) -> Arc<Self> {
        Arc::new(Self { answer, ended: Mutex::default() })
    }
    fn ended(&self) -> Vec<Ended> {
        self.ended.lock().expect("never poisoned").clone()
    }
}
impl Observer for Answers {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        (self.answer)(call)
    }
    fn leave(&self, _: &TypedCall<'_>, end: Ended) {
        self.ended.lock().expect("never poisoned").push(end);
    }
}

/// What `f` panicked with.
fn panicked(f: impl FnOnce()) -> Option<String> {
    catch_unwind(AssertUnwindSafe(f)).err().map(|p| panic_text(&*p))
}

/// Runs `f` when dropped, as a resource frees itself.
struct OnDrop<F: Fn()>(F);
impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_suite_passes_on_both_worlds_a_test_can_watch() {
    conformance::library_calls(&PartsRun).expect("observed!'s world");
    conformance::library_calls(&HostRun).expect("Host over an observed kernel");
}

/// A world that drops the hooks: without it, a case that never sees a step would pass.
struct Deaf;
impl ObservedRun for Deaf {
    type World = <HostRun as ObservedRun>::World;
    fn run(&self, _: &[Answer], program: Program<Self::World>, input: &str) -> (RunEnd, Vec<Step>) {
        (HostRun.run(&[], program, input).0, vec![])
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_suite_rejects_a_world_that_drops_the_hooks() {
    assert!(conformance::library_calls(&Deaf).is_err());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wrong {
    Nothing,
    TakesOnRunOnly,
    LocksFirst,
    DropsPoints,
    ForgetsToLeave,
    WritesErrno,
    ScribblesFirst,
    Refuses,
    DropsUnwinds,
}

/// A kernel that wraps another, as a sandbox does: right, or wrong in one way.
#[derive(Clone)]
struct Wrapper<K> {
    inner: K,
    wrong: Wrong,
    door: Arc<AtomicBool>,
    open: Arc<AtomicU32>,
}
impl<K> Wrapper<K> {
    fn over(inner: K, wrong: Wrong) -> Self {
        Self {
            inner,
            wrong,
            door: Arc::default(),
            open: Arc::default(),
        }
    }
}
impl<K: Kernel> SiteObserver for Wrapper<K> {
    #[track_caller]
    fn enter_call(&self, call: &TypedCall<'_>) -> Verdict {
        let locks = self.wrong == Wrong::LocksFirst;
        while locks && self.door.swap(true, Relaxed) {
            thread::sleep(Duration::from_millis(1));
        }
        let verdict = self.inner.enter_call(call);
        if locks {
            self.door.store(false, Relaxed);
        }
        let enters = if self.wrong == Wrong::TakesOnRunOnly { verdict == Verdict::Run } else { call.enters(verdict) };
        if enters {
            self.open.fetch_add(1, Relaxed);
        }
        verdict
    }
    #[track_caller]
    fn leave_call(&self, call: &TypedCall<'_>, end: CallEnd<'_>) {
        assert!(self.open.fetch_sub(1, Relaxed) > 0, "left without having entered");
        if self.wrong == Wrong::ForgetsToLeave && end.unwound() {
            return;
        }
        let kept = errno();
        if self.wrong == Wrong::ScribblesFirst {
            set_errno(2);
        }
        self.inner.leave_call(call, end);
        set_errno(if self.wrong == Wrong::WritesErrno { 3 } else { kept });
    }
    #[track_caller]
    fn enter_site(&self, site: &'static str, call: &'static str) {
        self.inner.enter_site(site, call);
    }
    #[track_caller]
    fn leave_site(&self) {
        self.inner.leave_site();
    }
    #[track_caller]
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        if self.wrong != Wrong::DropsPoints {
            self.inner.reach_point(point, payload);
        }
    }
}
// SAFETY: every call is the inner kernel's; `enter` only refuses.
unsafe impl<K: Kernel> Kernel for Wrapper<K> {
    const REACH: Reach = K::REACH;
    fn admits_real(&self, call: RawCall) -> bool {
        self.inner.admits_real(call)
    }
    #[track_caller]
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        if self.wrong == Wrong::Refuses {
            return Err(io::Error::from_raw_os_error(libc::ENOMEM));
        }
        self.inner.enter(call)
    }
    #[track_caller]
    fn leave(&self, call: &TypedCall<'_>, outcome: Result<(), &io::Error>) {
        self.inner.leave(call, outcome);
    }
    fn leave_unwound(&self, call: &TypedCall<'_>) {
        if self.wrong != Wrong::DropsUnwinds {
            self.inner.leave_unwound(call);
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_wrapper_check_passes_a_right_kernel_and_fails_each_wrong_one() {
    forwards(|inner| Wrapper::over(inner, Wrong::Nothing)).expect("one wrapper");
    forwards(|inner| Wrapper::over(Wrapper::over(inner, Wrong::Nothing), Wrong::Nothing)).expect("two wrappers");
    for wrong in [
        Wrong::TakesOnRunOnly,
        Wrong::LocksFirst,
        Wrong::DropsPoints,
        Wrong::ForgetsToLeave,
        Wrong::WritesErrno,
        Wrong::ScribblesFirst,
        Wrong::Refuses,
        Wrong::DropsUnwinds,
    ] {
        assert!(forwards(|inner| Wrapper::over(inner, wrong)).is_err(), "{wrong:?} passed");
    }
}

/// A fault that never happened must not pass for one that did, however the refusal is written.
#[test]
fn a_call_that_must_run_is_made_and_left_before_its_refusal_is_reported() {
    let by_name: fn(&TypedCall<'_>) -> Verdict = |call| call.refusal("ENOMEM");
    for (answer, left) in [(by_name, 0), (|_| Verdict::Refuse(ENOMEM), 1), (|_| Verdict::RunThenReport(ENOMEM), 1)] {
        let (observer, made) = (Answers::new(answer), Cell::new(0));
        let w = observed! { observer: Arc::clone(&observer) };
        let free = || {
            w.call::<PostSend>(7).run_always(|| {
                made.set(made.get() + 1);
                0
            });
        };
        assert_eq!(
            panicked(free).expect("reported"),
            "`card.post_send` is made whatever is answered: it cannot be refused; ask `call.refusable()`"
        );
        assert_eq!((made.get(), observer.ended()), (1, vec![Ended::Ok; left]));

        // While unwinding, a second panic would end the process.
        let text = panicked(|| {
            let _frees = OnDrop(free);
            panic!("the program panics");
        });
        assert_eq!((text.as_deref(), made.get()), (Some("the program panics"), 2));
    }
}

/// `failure` reads with the convention the entry declares, so a refused call is never a success.
#[test]
fn an_answer_is_read_with_the_convention_of_its_entry() {
    let w = observed! { observer: Answers::new(|call| call.refusal(call.codes()[0].0)) };
    assert_eq!(PostSend::failure(&w.call::<PostSend>(7).run(|| 0)), Some(ENOMEM));
    assert_eq!(PollCq::failure(&w.call::<PollCq>(7).run(|| 3)), Some(NO_CODE));
    assert_eq!((PostSend::failure(&0), PollCq::failure(&3)), (None, None));
}

#[test]
fn a_call_that_lists_no_failure_is_told_as_failed_and_cannot_be_refused() {
    let observer = Answers::new(|call| {
        assert!(!call.refusable());
        Verdict::Run
    });
    let w = observed! { observer: Arc::clone(&observer) };
    assert_eq!(QueryPort::failure(&w.call::<QueryPort>(7).run(|| 22)), NonZeroI32::new(22));
    assert_eq!(observer.ended(), [Ended::Failed(NonZeroI32::new(22).expect("not 0"))]);

    let w = observed! { observer: Answers::new(|_| Verdict::Refuse(ENOMEM)) };
    let text = panicked(|| {
        w.call::<QueryPort>(7).run(|| unreachable!("a rejected refusal makes no call"));
    });
    assert!(text.expect("rejected").starts_with("`card.query_port` cannot be answered with a failure"));
}

/// A netlink refusal with the kernel's words is told with its errno: the observer reads the code
/// inside the `NetlinkRefusal`, not the `NO_CODE` of an error without a raw code. The loopback
/// refuses a send binding with words ("Driver does not support netmem TX").
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_netlink_refusal_with_words_is_told_with_its_errno() {
    use worldports::{DmaBuf, MemfdFlags, Net as _, NetlinkRefusal, Os as _, World as _};
    let observer = Answers::new(|_| Verdict::Run);
    let w = observed! { observer: Arc::clone(&observer) };
    let lo = w.net().if_nametoindex("lo").expect("the loopback");
    let fd = w.os().memfd_create(c"words", MemfdFlags::CLOEXEC).expect("memfd_create");
    let buf = DmaBuf::from_exported(fd, 4096);
    let e = w.net().devmem_bind_tx(lo, &buf).map(|b| b.id()).expect_err("the loopback cannot send from device memory");
    assert!(e.get_ref().is_some_and(|r| r.is::<NetlinkRefusal>()), "the kernel's words: {e:?}");
    let code = NonZeroI32::new(libc::EOPNOTSUPP).expect("not 0");
    assert_eq!(observer.ended().last(), Some(&Ended::Failed(code)), "{e}");
}
