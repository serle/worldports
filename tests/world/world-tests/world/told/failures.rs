//! A call that fails is told as one that works is: entered once and left once. Each call here
//! fails before its system call (a descriptor of no part of the host's) or at it (a path, a
//! program or a region that is not there).

use std::{
    any::Any,
    collections::BTreeMap,
    io,
    num::NonZeroI32,
    os::fd::{AsFd, AsRawFd},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    process,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

use worldports::{
    AsDescriptor, Clock, Cns, Command, EventfdFlags, FallocateFlags, FileTimes, FlockOp, MapFlags, PageSize, ProcessAdvice, Prot, Reach, Seals, StatusFlag, StatxMask, SyncRangeFlags, Timestamp,
    Verdict, World, prelude::*,
};
use worldports_host::{
    Ended, Host, HostDescriptor, Kernel, Leaked, LibcFd, LibcJoinHandle, LibcMapping, LibcOs, LibcPoller, Observed, Observer, PosixRegion, RawCall, SiteObserver, StdFs, TypedCall, observed,
};

use crate::{alone, net_messages::in_a_child};

/// A handle with no descriptor, as a double's in-memory file is to the host's parts.
struct Foreign;
impl<C: Clock, K: Kernel> AsDescriptor<LibcOs<C, K>> for Foreign {
    fn as_descriptor(&self) -> HostDescriptor<'_> {
        HostDescriptor::FOREIGN
    }
}
impl<K: Kernel> AsDescriptor<StdFs<K>> for Foreign {
    fn as_descriptor(&self) -> HostDescriptor<'_> {
        HostDescriptor::FOREIGN
    }
}

/// How often each call was entered, left with a failure, and left by a panic.
#[derive(Default)]
struct Pairs(Mutex<BTreeMap<&'static str, (u32, u32, u32)>>);
impl Observer for Pairs {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        self.0.lock().expect("never poisoned").entry(call.entry()).or_default().0 += 1;
        Verdict::Run
    }
    fn leave(&self, call: &TypedCall<'_>, end: Ended) {
        let mut pairs = self.0.lock().expect("never poisoned");
        let counts = pairs.entry(call.entry()).or_default();
        match end {
            Ended::Failed(_) => counts.1 += 1,
            Ended::Panicked => counts.2 += 1,
            _ => {}
        }
    }
}

/// Asserts each answer is an error.
macro_rules! fails {
    ($($call:expr),* $(,)?) => {$(
        assert!($call.is_err(), "{} answered Ok", stringify!($call));
    )*};
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_call_that_fails_is_entered_once_and_left_once_with_its_failure() {
    let pairs = Arc::new(Pairs::default());
    let w = observed! { observer: Arc::clone(&pairs) };
    let (os, fs, far) = (w.os(), w.fs(), Timestamp::MAX);
    fails![
        os.dup(&Foreign),
        os.dup_cloexec(&Foreign),
        os.fcntl_getfl(&Foreign),
        os.fcntl_setfl(&Foreign, StatusFlag::NonBlock, true),
        os.fcntl_getfd(&Foreign),
        os.kcmp_file(&Foreign, &Foreign),
        os.eventfd_read(&Foreign),
        os.eventfd_read_by(&Foreign, far),
        os.eventfd_write(&Foreign, 1),
        os.eventfd_write_by(&Foreign, 1, far),
        os.mmap_file(&Foreign, 0, 4096, Prot::READ, MapFlags::PRIVATE),
        os.process_madvise(&Foreign, &[], ProcessAdvice::Cold),
        os.add_seals(&Foreign, Seals::SEAL),
        os.get_seals(&Foreign),
        os.nvme_identify(&Foreign, Cns::Controller),
        os.nvme_namespace(&Foreign),
        fs.sync_all(&Foreign),
        fs.sync_data(&Foreign),
        fs.file_flags(&Foreign),
        fs.set_times(&Foreign, FileTimes::default()),
        fs.sync_file_range(&Foreign, 0, 1, SyncRangeFlags::WRITE),
        fs.fstat(&Foreign),
        fs.fstatfs(&Foreign),
        fs.statx(&Foreign, StatxMask::BASIC_STATS),
        fs.set_len(&Foreign, 0),
        fs.fallocate(&Foreign, FallocateFlags::empty(), 0, 1),
        fs.flock(&Foreign, FlockOp::EXCLUSIVE),
        fs.xattr_get(&Foreign, c"user.spx", &mut [0; 8]),
        fs.read(Path::new("/nonexistent/spx")),
        fs.read_to_string(Path::new("/nonexistent/spx")),
        fs.metadata(Path::new("/nonexistent/spx")),
        fs.remove_file(Path::new("/nonexistent/spx")),
        w.shm().open("/worldports-told-no-such-region"),
        w.shm().unlink("spx\0feed"),
        w.processes().spawn(&Command::new("/nonexistent/spx"), &[]),
    ];
    let pairs = pairs.0.lock().expect("never poisoned");
    let uneven: Vec<_> = pairs.iter().filter(|(entry, counts)| entry.contains('.') && **counts != (1, 1, 0)).collect();
    assert!(uneven.is_empty(), "entered, left with a failure and left by a panic, by call: {uneven:?}");
    assert_eq!(pairs.keys().filter(|entry| entry.contains('.')).count(), 35, "{:?}", pairs.keys());
}

/// The program's own code runs inside some calls: a spin's predicate. Its panic passes through
/// the call, which is left as it does.
#[test]
fn a_call_whose_body_panics_is_left_as_the_panic_passes() {
    let pairs = Arc::new(Pairs::default());
    let w = observed! { observer: Arc::clone(&pairs) };
    let spun = catch_unwind(AssertUnwindSafe(|| w.os().spin_until_by::<()>(&[], Timestamp::MAX, || panic!("the program's predicate panics"))));
    assert!(spun.is_err());
    assert_eq!(pairs.0.lock().expect("never poisoned").get("os.spin_until_by"), Some(&(1, 0, 1)));
}

/// Hears every call's start and end, and admits no real call of the environment's.
#[derive(Clone, Default)]
struct NoEnv(Arc<Mutex<Vec<(&'static str, &'static str)>>>);
impl NoEnv {
    fn heard(&self, what: &'static str, call: &TypedCall<'_>) {
        self.0.lock().expect("never poisoned").push((what, call.entry()));
    }
}
impl SiteObserver for NoEnv {}
// SAFETY: every call it admits is the real one; the others are not made.
unsafe impl Kernel for NoEnv {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        call != RawCall::StdEnv
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        self.heard("enter", call);
        Ok(())
    }
    fn leave(&self, call: &TypedCall<'_>, _: Result<(), &io::Error>) {
        self.heard("leave", call);
    }
    fn leave_unwound(&self, call: &TypedCall<'_>) {
        self.heard("unwound", call);
    }
}

/// A call that cannot fail stops the program when its kernel does not admit the real call it
/// makes. It was entered, so it is left as the panic passes.
#[test]
fn a_call_that_stops_for_a_real_call_not_admitted_is_left() {
    let kernel = NoEnv::default();
    let w = Host::with_kernel(kernel.clone());
    assert!(catch_unwind(AssertUnwindSafe(|| w.env().var_os("SPX_FEED_DIR"))).is_err());
    assert_eq!(*kernel.0.lock().expect("never poisoned"), [("enter", "env.var_os"), ("unwound", "env.var_os")]);
}

/// Refuses every call, also those that cannot fail.
#[derive(Clone)]
struct RefusesAll;
impl SiteObserver for RefusesAll {}
// SAFETY: it makes no call of its own, and the calls made over it are the real ones.
unsafe impl Kernel for RefusesAll {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, _: &TypedCall<'_>) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::EIO))
    }
}

/// Reads the world's clock and page size when dropped.
struct ReadsOnDrop<'a, W: World>(&'a W, &'a Mutex<Option<(Timestamp, usize)>>);
impl<W: World> Drop for ReadsOnDrop<'_, W> {
    fn drop(&mut self) {
        *self.1.lock().expect("never poisoned") = Some((self.0.clock().now(), self.0.os().page_size().get()));
    }
}

/// A call that cannot fail panics when its kernel refuses it. On a thread that is already
/// unwinding that would be a second panic, which ends the process: there the call is made.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_refused_call_that_cannot_fail_is_made_while_a_panic_unwinds() {
    let (w, read) = (Host::with_kernel(RefusesAll), Mutex::new(None));
    let refused = catch_unwind(AssertUnwindSafe(|| w.os().page_size())).expect_err("off an unwinding thread the refusal is reported");
    assert!(message(&*refused).contains("cannot fail, and the kernel refused it"), "{}", message(&*refused));
    let first = catch_unwind(AssertUnwindSafe(|| {
        let _reads = ReadsOnDrop(&w, &read);
        panic!("the program panics");
    }));
    assert_eq!(message(&*first.expect_err("the program's panic passes")), "the program panics");
    assert!(read.lock().expect("never poisoned").is_some_and(|(_, page)| page >= 4096));
}

/// Hears every call's start and end, and refuses a descriptor's drop.
#[derive(Default)]
struct KeepsFds(Mutex<Vec<(&'static str, &'static str)>>);
impl Observer for KeepsFds {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        self.0.lock().expect("never poisoned").push(("enter", call.entry()));
        if call.entry() == "LibcFd::drop" { Verdict::Refuse(NonZeroI32::MIN) } else { Verdict::Run }
    }
    fn leave(&self, call: &TypedCall<'_>, _: Ended) {
        self.0.lock().expect("never poisoned").push(("leave", call.entry()));
    }
}

/// A drop cannot be refused: the refusal is reported by a panic, and the descriptor is still
/// closed through its kernel and the drop left.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_drop_that_is_refused_is_still_made_and_left() {
    let heard = Arc::new(KeepsFds::default());
    let w = observed! { observer: Arc::clone(&heard) };
    let fd = w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let number = fd.as_fd().as_raw_fd();
    assert!(catch_unwind(AssertUnwindSafe(|| drop(fd))).is_err(), "the refusal is reported");
    // SAFETY: `fcntl(F_GETFD)` reads no memory.
    assert_eq!(unsafe { libc::fcntl(number, libc::F_GETFD) }, -1, "the descriptor is closed");
    assert_eq!(
        *heard.0.lock().expect("never poisoned"),
        [("enter", "os.eventfd"), ("leave", "os.eventfd"), ("enter", "LibcFd::drop"), ("leave", "LibcFd::drop")]
    );
}

/// An observer with assertions of its own: none of its calls may panic, and no descriptor may be
/// dropped, which it also refuses.
struct Asserts;
impl Observer for Asserts {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        if call.entry() == "LibcFd::drop" { Verdict::Refuse(NonZeroI32::MIN) } else { Verdict::Run }
    }
    fn leave(&self, call: &TypedCall<'_>, end: Ended) {
        assert!(end != Ended::Panicked && call.entry() != "LibcFd::drop", "the observer's own assertion on {}", call.entry());
    }
}

/// Returns a panic's message.
fn message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .expect("a panic with a message")
}

/// The observer's `leave` is called while the predicate's panic unwinds. Its own panic there would
/// end the process: the world keeps it, the test sees the first panic, and the kept one is raised
/// by the world's next call.
#[test]
fn an_observer_that_panics_while_a_call_unwinds_fails_the_test_at_the_next_call() {
    let w = observed! { observer: Asserts };
    let spin = |done: fn() -> Option<()>| catch_unwind(AssertUnwindSafe(|| w.os().spin_until_by(&[], Timestamp::MAX, done)));
    let first = spin(|| panic!("the program's predicate panics")).expect_err("the predicate's panic passes");
    assert_eq!(message(&*first), "the program's predicate panics");
    let raised = spin(|| Some(())).expect_err("the observer's panic is raised");
    assert_eq!(message(&*raised), "the observer's own assertion on os.spin_until_by");
    assert_eq!(spin(|| Some(())).expect("it is raised once"), Some(()));
}

/// With no later call, the kept panic is raised when the world is dropped.
#[test]
fn an_observer_that_panics_while_a_call_unwinds_fails_the_test_when_its_world_is_dropped() {
    let w = observed! { observer: Asserts };
    let first = catch_unwind(AssertUnwindSafe(|| w.os().spin_until_by::<()>(&[], Timestamp::MAX, || panic!("the program's predicate panics"))));
    assert!(first.is_err());
    let raised = catch_unwind(AssertUnwindSafe(move || drop(w))).expect_err("the observer's panic is raised");
    assert_eq!(message(&*raised), "the observer's own assertion on os.spin_until_by");
}

/// A drop that is refused reports it by a panic, and is made and left as that panic unwinds: an
/// observer's panic in that `leave` is kept too.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn an_observer_that_panics_as_a_refused_drop_is_left_fails_the_test_at_the_next_call() {
    let w = observed! { observer: Asserts };
    let fd = w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let number = fd.as_fd().as_raw_fd();
    let refused = catch_unwind(AssertUnwindSafe(|| drop(fd))).expect_err("the refusal is reported");
    assert!(message(&*refused).contains("cannot be refused"), "{}", message(&*refused));
    // SAFETY: `fcntl(F_GETFD)` reads no memory.
    assert_eq!(unsafe { libc::fcntl(number, libc::F_GETFD) }, -1, "the descriptor is closed");
    let raised = catch_unwind(AssertUnwindSafe(|| w.os().spin_until_by(&[], Timestamp::MAX, || Some(())))).expect_err("the observer's panic is raised");
    assert_eq!(message(&*raised), "the observer's own assertion on LibcFd::drop");
}

/// Counts every hook it hears.
#[derive(Default)]
struct Count(AtomicU32);
impl Observer for Count {
    fn enter(&self, _: &TypedCall<'_>) -> Verdict {
        self.0.fetch_add(1, Ordering::Relaxed);
        Verdict::Run
    }
    fn leave(&self, _: &TypedCall<'_>, _: Ended) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// In a forked child the observer is told nothing: neither the child's calls nor the drops of
/// what it inherited.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_forked_child_tells_its_observer_nothing() {
    if !alone() {
        return;
    }
    static HEARD: OnceLock<Arc<Count>> = OnceLock::new();
    static FD: Mutex<Option<LibcFd<Observed<Arc<Count>>>>> = Mutex::new(None);
    let heard = HEARD.get_or_init(Arc::default);
    let w = observed! { observer: Arc::clone(heard) };
    *FD.lock().expect("never poisoned") = Some(w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd"));
    assert_eq!(heard.0.load(Ordering::Relaxed), 2);
    assert!(in_a_child(|| {
        let before = HEARD.get().expect("set").0.load(Ordering::Relaxed);
        let fd = FD.lock().expect("never poisoned").take().expect("set before the fork");
        let made = Host.os().dup(&fd).is_ok();
        drop(fd);
        made && HEARD.get().expect("set").0.load(Ordering::Relaxed) == before
    }));
    drop(FD.lock().expect("never poisoned").take());
    assert_eq!(heard.0.load(Ordering::Relaxed), 4, "the parent's drop is told");
}

/// The releases [`HearsReleases`] counts, and after them the resources it is told are kept.
const RELEASES: [&str; 4] = ["LibcFd::drop", "LibcMapping::drop", "PosixRegion::drop", "LibcJoinHandle::drop"];
static HEARD: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];

/// A kernel that is no observer's: the real one, counting each release it is told of and each
/// kept resource. It takes no lock, so a forked child can ask it too.
#[derive(Clone, Copy)]
struct HearsReleases;
impl HearsReleases {
    fn heard() -> [u32; 5] {
        [0, 1, 2, 3, 4].map(|i| HEARD[i].load(Ordering::Relaxed))
    }
}
impl SiteObserver for HearsReleases {}
// SAFETY: every call is the real one.
unsafe impl Kernel for HearsReleases {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        if let Some(i) = RELEASES.iter().position(|release| *release == call.entry()) {
            HEARD[i].fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
    fn leak(&self, _: Leaked<'_>) {
        HEARD[4].fetch_add(1, Ordering::Relaxed);
    }
}

/// One of each handle whose drop tells its kernel and releases something in a forked child.
struct Handles {
    fd: LibcFd<HearsReleases>,
    #[expect(dead_code, reason = "held to be dropped")]
    map: LibcMapping<HearsReleases>,
    region: PosixRegion<HearsReleases>,
    poller: LibcPoller<HearsReleases>,
    #[expect(dead_code, reason = "held to be dropped")]
    thread: Option<LibcJoinHandle<(), HearsReleases>>,
}
impl Handles {
    fn made(thread: bool) -> Self {
        let w = Host::with_kernel(HearsReleases);
        let name = format!("worldports-forked-{}", process::id());
        let region = w.shm().create(&name, 4096, PageSize::Base).expect("create");
        w.shm().unlink(&name).expect("unlink");
        Self {
            fd: w.os().eventfd(0, EventfdFlags::empty()).expect("eventfd"),
            map: w.os().mmap_anon(4096, Prot::READ, MapFlags::PRIVATE).expect("mmap_anon"),
            region,
            poller: w.os().poller_create().expect("poller_create"),
            thread: thread.then(|| w.threads().spawn("spx-idle", || ()).expect("spawn")),
        }
    }
}

/// A handle remembers the process that made it. In a forked child, the drop of a handle the
/// parent made releases the child's copy and tells no kernel, a kept resource included; the drop
/// of a handle the child made tells its kernel once, as in any process.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_forked_child_tells_no_kernel_of_the_handles_it_inherited_and_tells_of_its_own() {
    if !alone() {
        return;
    }
    static INHERITED: Mutex<Option<Handles>> = Mutex::new(None);
    *INHERITED.lock().expect("never poisoned") = Some(Handles::made(true));
    assert!(in_a_child(|| {
        let before = HearsReleases::heard();
        let inherited = INHERITED.lock().expect("never poisoned").take().expect("set before the fork");
        let numbers = [inherited.fd.as_fd().as_raw_fd(), inherited.poller.as_fd().as_raw_fd(), inherited.region.as_fd().as_raw_fd()];
        drop(inherited);
        // SAFETY: `fcntl(F_GETFD)` reads no memory.
        let closed = numbers.iter().all(|number| unsafe { libc::fcntl(*number, libc::F_GETFD) } == -1);
        let silent = HearsReleases::heard() == before;
        drop(Handles::made(false));
        // The descriptor and the poller's are two `LibcFd` drops.
        let own = HearsReleases::heard() == [before[0] + 2, before[1] + 1, before[2] + 1, before[3], before[4]];
        closed && silent && own
    }));
    let before = HearsReleases::heard();
    drop(INHERITED.lock().expect("never poisoned").take());
    let after = HearsReleases::heard();
    assert_eq!(after[..4], [before[0] + 2, before[1] + 1, before[2] + 1, before[3] + 1], "the parent's drops are told");
}
