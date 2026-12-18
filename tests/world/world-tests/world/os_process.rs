//! Conformance of the process, descriptor, scheduling and wait calls: each case returns a
//! world's answers, compared by what holds on every machine (an answer's shape, a set-then-get
//! round trip, an identity's consistency), on `Host` and on `parts! {}`.

use std::{
    cmp::Ordering,
    ffi::{c_int, c_void},
    io::{self, IoSlice},
    num::{NonZeroU64, NonZeroUsize},
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    ptr,
    sync::{
        atomic::{self, AtomicU32, AtomicU64},
        mpsc,
    },
    thread,
    time::Duration,
};

use worldports::{
    AccessMode, AsDescriptor, Clock, EventfdFlags, FileHandle, Interest, MapFlags, MemfdFlags, OpenOptions, Pid, PollEntry, Prot, Rlimit, RlimitResource, RwFlags, SchedPolicy, Signal, StatusFlag,
    StatusFlags, WaitEnd, Watched, World, prelude::*,
};
use worldports_host::{Host, Kernel, LibcOs, Linux, parts};

use crate::{alike, kernel::counted, shape};

const PAGE: usize = 4096;

/// Identities: a PID, its parent, a thread id, a pidfd of itself, a null signal to itself (through the signals part), its
/// process group both ways, and whether it and the parent exist.
pub(crate) fn identity<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let me = os.getpid();
    vec![
        format!("main thread is the process {}", os.gettid().as_raw() == me.as_raw()),
        format!("parent differs {}", os.getppid() != me),
        format!("pidfd {}", shape(&os.pidfd_open(me))),
        format!("signal 0 {}", shape(&w.signals().kill(me, Signal::from_raw(0)))),
        format!("uid and euid agree {}", os.getuid() == os.geteuid()),
        format!("uname Linux {:?}", os.uname().map(|u| u.sysname)),
        format!("group both ways {:?}", os.getpgid(me).map(|g| g == os.getpgrp())),
        format!("into its own group {}", shape(&os.setpgid(me, os.getpgrp()))),
        format!("exists {:?}, init exists {:?}", os.process_exists(me), os.process_exists(Pid::INIT)),
    ]
}

/// Doors: `os.getpid`, `os.getppid`, `os.gettid`, `os.pidfd_open`, `os.kill`, `os.geteuid`,
/// `os.getuid`, `os.uname`, `os.getpgid`, `os.getpgrp`, `os.setpgid`, `os.process_exists`.
#[test]
#[cfg_attr(miri, ignore = "real process calls")]
fn identities_answer_alike() {
    // A test thread is not the main thread: run on a fresh one whose own tid is checked.
    let sys = thread::spawn(|| identity(&Host)).join().expect("system");
    let sim = thread::spawn(|| identity(&parts! {})).join().expect("sim");
    alike(&sys, &sim);
    alike(&sys, &thread::spawn(|| identity(&counted())).join().expect("over a kernel"));
}

/// Descriptors: a memfd duplicated both ways, its flags, `kcmp` of the copies, a status flag set
/// and cleared.
pub(crate) fn descriptors<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let fd = os.memfd_create(c"fds", MemfdFlags::CLOEXEC).expect("memfd_create");
    let a = os.dup(&fd).expect("dup");
    let b = os.dup_cloexec(&fd).expect("dup_cloexec");
    let nonblock = |on| {
        os.fcntl_setfl(&a, StatusFlag::NonBlock, on)
            .and_then(|()| os.fcntl_getfl(&a))
            .map(|f| f.contains(StatusFlags::NONBLOCK))
    };
    vec![
        format!("dup keeps no cloexec {:?}", os.fcntl_getfd(&a).map(|f| f & libc::FD_CLOEXEC)),
        format!("dup_cloexec sets it {:?}", os.fcntl_getfd(&b).map(|f| f & libc::FD_CLOEXEC)),
        format!("access mode {:?}", os.fcntl_getfl(&a).map(StatusFlags::access)),
        format!("same file {:?}", os.kcmp_file(&a, &b).map(|o| o == Ordering::Equal)),
        format!("nonblocking set {:?}, cleared {:?}", nonblock(true), nonblock(false)),
    ]
}

/// Doors: `os.dup`, `os.dup_cloexec`, `os.fcntl_getfd`, `os.fcntl_getfl`, `os.fcntl_setfl`, `os.kcmp_file`.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn descriptors_answer_alike() {
    assert_eq!(descriptors(&Host)[2], format!("access mode {:?}", Ok::<_, ()>(AccessMode::ReadWrite)));
    alike(&descriptors(&Host), &descriptors(&parts! {}));
    alike(&descriptors(&Host), &descriptors(&counted()));
}

/// A descriptor number a driver was handed and may have closed: its flags and its file read
/// while it is open, `EBADF` once it is closed, with no `BorrowedFd` claiming it is open.
///
/// The driver's descriptor is a copy at a high number (4096, or half the soft `RLIMIT_NOFILE` when
/// that is lower, as under `cargo test`'s 1024), so another test thread opening a descriptor (the
/// lowest free number) does not take the number once it is closed.
fn numbers<C: Clock>(os: &LibcOs<C>) -> Vec<String> {
    let original = os.memfd_create(c"export", MemfdFlags::CLOEXEC).expect("memfd_create");
    let other = os.memfd_create(c"other", MemfdFlags::CLOEXEC).expect("memfd_create");
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is a writable `rlimit`.
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) }, 0, "getrlimit");
    let floor = c_int::try_from((limit.rlim_cur / 2).min(4096)).expect("at most 4096");
    // SAFETY: `F_DUPFD_CLOEXEC` on an open descriptor makes a new one this function owns and
    // closes below; it touches no memory.
    let n = unsafe { libc::fcntl(original.as_fd().as_raw_fd(), libc::F_DUPFD_CLOEXEC, floor) };
    assert!(n >= floor, "F_DUPFD_CLOEXEC: {}", io::Error::last_os_error());
    let open = vec![
        format!("open: flags {:?}", os.fcntl_getfd_number(n).map(|f| f & libc::FD_CLOEXEC)),
        format!("open: same file {:?}", os.kcmp_file_number(&original, n).map(|o| o == Ordering::Equal)),
        format!("open: another file {:?}", os.kcmp_file_number(&other, n).map(|o| o == Ordering::Equal)),
    ];
    // SAFETY: `n` is the descriptor made above, owned here and closed once.
    assert_eq!(unsafe { libc::close(n) }, 0, "close");
    let errno = |r: io::Result<()>| r.map_err(|e| e.raw_os_error());
    let closed = vec![
        format!("closed: flags {:?}", errno(os.fcntl_getfd_number(n).map(drop))),
        format!("closed: kcmp {:?}", errno(os.kcmp_file_number(&original, n).map(drop))),
    ];
    [open, closed].concat()
}

/// Doors: `os.fcntl_getfd_number`, `os.kcmp_file_number`.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn descriptor_numbers_answer_alike() {
    let system = numbers(Host.os());
    assert_eq!(
        system,
        [
            "open: flags Ok(1)",
            "open: same file Ok(true)",
            "open: another file Ok(false)",
            "closed: flags Err(Some(9))",
            "closed: kcmp Err(Some(9))"
        ]
    );
    alike(&system, &numbers(parts! {}.os()));
}

/// Limits, capabilities and per-thread knobs: set-then-get round trips that hold on any host.
pub(crate) fn knobs<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let nofile = os.getrlimit(RlimitResource::Nofile).expect("getrlimit");
    let lower = Rlimit {
        soft: nofile.soft.map(|s| s.min(512)),
        hard: nofile.hard,
    };
    let mut out = vec![
        format!("setrlimit {}", shape(&os.setrlimit(RlimitResource::Nofile, lower))),
        format!("round trip {:?}", os.getrlimit(RlimitResource::Nofile).map(|l| l == lower)),
        format!("capget {}", shape(&os.capget())),
    ];
    out.push(format!("merge set {}", shape(&os.prctl_set_memory_merge(false))));
    out.push(format!("merge get {:?}", os.prctl_get_memory_merge()));
    out.push(format!("thp set {}", shape(&os.prctl_set_thp_disable(true))));
    out.push(format!("thp get {:?}", os.prctl_get_thp_disable()));
    out.push(format!("thp unset {}", shape(&os.prctl_set_thp_disable(false))));
    out.push(format!("stack {:?}", os.pthread_getattr_np().map(|s| s.len > 0)));
    out
}

/// Doors: `os.getrlimit`, `os.setrlimit`, `os.capget`, `os.prctl_set_memory_merge`, `os.prctl_get_memory_merge`, `os.prctl_set_thp_disable`, `os.prctl_get_thp_disable`, `os.pthread_getattr_np`.
#[test]
#[cfg_attr(miri, ignore = "real process calls")]
fn limits_and_knobs_answer_alike() {
    let sys = thread::spawn(|| knobs(&Host)).join().expect("system");
    let sim = thread::spawn(|| knobs(&parts! {})).join().expect("sim");
    alike(&sys, &sim);
    alike(&sys, &thread::spawn(|| knobs(&counted())).join().expect("over a kernel"));
}

/// Scheduling: the affinity set back to itself, the default policy, a lower priority, the CPU
/// the thread runs on being one it may run on.
pub(crate) fn scheduling<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let set = os.sched_getaffinity(None).expect("sched_getaffinity");
    let cpu = os.sched_getcpu().expect("sched_getcpu");
    vec![
        format!("affinity not empty {}", !set.is_empty()),
        format!("set back {}", shape(&os.sched_setaffinity(None, &set))),
        format!("runs inside it {}", set.contains(cpu)),
        format!("policy {:?}", os.sched_getscheduler(None)),
        format!("other {}", shape(&os.sched_setscheduler(None, SchedPolicy::Other, 0))),
        format!("other with a priority {}", shape(&os.sched_setscheduler(None, SchedPolicy::Other, 5))),
        format!("nicer {}", shape(&os.setpriority(None, 5))),
    ]
}

/// Doors: `os.sched_getaffinity`, `os.sched_setaffinity`, `os.sched_getcpu`, `os.sched_getscheduler`, `os.sched_setscheduler`, `os.setpriority`.
#[test]
#[cfg_attr(miri, ignore = "real scheduling calls")]
fn scheduling_answers_alike() {
    let sys = thread::spawn(|| scheduling(&Host)).join().expect("system");
    let sim = thread::spawn(|| scheduling(&parts! {})).join().expect("sim");
    alike(&sys, &sim);
    alike(&sys, &thread::spawn(|| scheduling(&counted())).join().expect("over a kernel"));
}

/// Waits whose condition already holds return at once; a wake with no waiter wakes none; a
/// deadline already passed ends a spin with its last look.
fn waits<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let word = AtomicU32::new(1);
    let wide = AtomicU64::new(1);
    let far = w.clock().now() + Duration::from_secs(3600);
    let past = w.clock().now();
    vec![
        format!("spins {:?} {:?}", os.spin_wait_by(&word, 0, far), os.spin_wait64_by(&wide, 0, far)),
        format!("until {:?}", os.spin_until_by(&[Watched::from(&word)], far, || Some(7))),
        format!("past {:?}", os.spin_wait_by(&word, 1, past)),
        format!("changed {:?}", os.futex_wait_by(&word, 0, far)),
        format!("timed out {:?}", os.futex_wait_by(&word, 1, past)),
        format!("woke {}", os.futex_wake(&word, 1)),
    ]
}

/// Doors: `os.futex_wait_by`, `os.futex_wake`, `os.spin_wait_by`, `os.spin_wait64_by`,
/// `os.spin_until_by`.
#[test]
#[cfg_attr(miri, ignore = "real futex calls")]
fn waits_answer_alike() {
    let system = waits(&Host);
    assert_eq!(
        system[..5],
        [
            "spins Some(1) Some(1)",
            "until Some(7)",
            "past None",
            &format!("changed {:?}", Some(WaitEnd::Changed)),
            "timed out None"
        ]
    );
    alike(&system, &waits(&parts! {}));
    alike(&waits(&Host), &waits(&counted()));
}

/// A descriptor exists both ways: a sanity check that the memfd door used above is real.
#[test]
#[cfg_attr(miri, ignore = "`memfd_create` is a foreign call Miri cannot make")]
fn a_memfd_is_a_real_descriptor_in_both() {
    let fd = Host.os().memfd_create(c"x", MemfdFlags::CLOEXEC).map(|f| f.as_fd().try_clone_to_owned().is_ok());
    assert!(matches!(fd, Ok(true)));
    let w = parts! {};
    assert!(w.os().memfd_create(c"x", MemfdFlags::CLOEXEC).is_ok_and(|f| f.as_fd().try_clone_to_owned().is_ok()));
}

/// A helper's body: stores 1 in the word `arg` points to, and returns 7. It touches no thread-local
/// and no lock, so it is sound on a stack of its own while sharing the caller's memory.
extern "C" fn mark(arg: *mut c_void) -> c_int {
    // SAFETY: `arg` is the address of an `AtomicU32` the caller keeps alive until it has waited for
    // this helper.
    let word = unsafe { &*arg.cast::<AtomicU32>() };
    word.store(1, atomic::Ordering::SeqCst);
    7
}

/// A helper's body that ends by a signal: `SIGKILL` to itself (no handler of the caller's can
/// catch it), by raw system calls only.
extern "C" fn fault(_: *mut c_void) -> c_int {
    // SAFETY: `getpid` reads no memory and succeeds, so glibc writes no `errno`.
    let me = unsafe { libc::syscall(libc::SYS_getpid) };
    // SAFETY: as `getpid`: `kill` of this helper reads no memory and succeeds.
    unsafe { libc::syscall(libc::SYS_kill, me, libc::SIGKILL) };
    0
}

/// Two helpers on a stack of their own: one stores to the caller's memory and exits 7, one ends by
/// a signal; each is reaped by the `__WALL` wait, the only wait a helper with no exit signal
/// answers.
pub(crate) fn helpers<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let stack = os.mmap_anon(64 << 10, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let word = AtomicU32::new(0);
    let arg = (&raw const word).cast_mut().cast::<c_void>();
    // SAFETY: `stack` is this case's alone and stays mapped until the wait below returns; `mark`
    // is sound on it (its doc), and `word` outlives the helper.
    let pid = unsafe { os.clone_vm(mark, arg, &stack, Default::default()) }.expect("clone_vm");
    let far = w.clock().now() + Duration::from_secs(60);
    let exited = os.waitpid_wall_by(pid, far);
    let stored = word.load(atomic::Ordering::SeqCst);
    // SAFETY: as above; `fault` touches nothing of the caller's.
    let pid = unsafe { os.clone_vm(fault, ptr::null_mut(), &stack, Default::default()) }.expect("clone_vm");
    let signalled = os.waitpid_wall_by(pid, far);
    let gone = os.waitpid_wall(pid).map_err(|e| e.raw_os_error());
    vec![format!("{exited:?} stored {stored}"), format!("{signalled:?}"), format!("reaped once {gone:?}")]
}

/// Doors: `os.clone_vm`, `os.waitpid_wall`, `os.waitpid_wall_by`.
#[test]
#[cfg_attr(miri, ignore = "real clone and wait")]
fn a_helper_shares_memory_and_is_reaped_alike() {
    let system = helpers(&Host);
    assert_eq!(system, ["Ok(Some(Exited(7))) stored 1", "Ok(Some(Signalled(Signal(9))))", "reaped once Err(Some(10))"]);
    alike(&system, &helpers(&parts! {}));
    alike(&system, &helpers(&counted()));
}

/// The calling thread's own stack: the page holding a local locked, seen resident, unlocked; a
/// range past the stack refused; and the thread's handle, the same twice and another thread's
/// different.
pub(crate) fn own_stack<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let stack = os.pthread_getattr_np().expect("pthread_getattr_np");
    let local = 0_u8;
    let page = (&raw const local).addr() & !(PAGE - 1);
    let here = page - stack.addr..page - stack.addr + PAGE;
    let mut resident = [0_u8; 1];
    let past = stack.len..stack.len + PAGE;
    let me = os.pthread_self();
    let other = thread::scope(|s| s.spawn(|| os.pthread_self()).join().expect("a thread"));
    vec![
        format!("mlock {}", shape(&os.mlock_stack(&stack, here.clone()))),
        format!("mincore {} resident {}", shape(&os.mincore_stack(&stack, here.clone(), &mut resident)), resident[0] & 1),
        format!("munlock {}", shape(&os.munlock_stack(&stack, here))),
        format!(
            "past the stack {} {}",
            shape(&os.mlock_stack(&stack, past.clone())),
            shape(&os.mincore_stack(&stack, past, &mut resident))
        ),
        format!("same handle {} other differs {}", me == os.pthread_self(), me != other),
    ]
}

/// Doors: `os.mlock_stack`, `os.munlock_stack`, `os.mincore_stack`, `os.pthread_self`, `os.pthread_getattr_np`.
#[test]
#[cfg_attr(miri, ignore = "real locking and residency calls")]
fn the_threads_own_stack_answers_alike() {
    let system = thread::spawn(|| own_stack(&Host)).join().expect("system");
    assert_eq!(system[0], "mlock ok", "{system:?}");
    let sim = thread::spawn(|| own_stack(&parts! {})).join().expect("sim");
    alike(&system, &sim);
    alike(&system, &thread::spawn(|| own_stack(&counted())).join().expect("over a kernel"));
}

/// The kernel's sentinel for the pidfs root (`FD_PIDFS_ROOT`, -10002), which a program names as its
/// own constant and the world passes to the kernel as given.
// SAFETY: the kernel reads -10002 as the pidfs root wherever a mount descriptor is taken; it is
// never a descriptor number, so nothing closes or reuses it, and it is not -1.
const FD_PIDFS_ROOT: BorrowedFd<'static> = unsafe { BorrowedFd::borrow_raw(-10002) };

/// `FILEID_KERNFS`, the handle type of a pidfs inode.
const FILEID_KERNFS: i32 = 0xfe;

/// A block store's process identity: the process's pidfd, reopened from its pidfs inode through the
/// pidfs root, is the same file. The root is a kernel number, so the case runs on a world whose
/// files part takes a borrowed descriptor.
pub(crate) fn pidfs_reopen<W: World>(w: &W) -> String
where
    for<'a> BorrowedFd<'a>: AsDescriptor<W::Fs>,
{
    let (os, fs) = (w.os(), w.fs());
    let me = os.pidfd_open(os.getpid()).expect("pidfd_open");
    let id = fs.fstat(&me).expect("fstat").id;
    let handle = FileHandle::new(FILEID_KERNFS, id.ino.to_ne_bytes().to_vec());
    let again = fs.open_by_handle_at(&FD_PIDFS_ROOT, &handle, OpenOptions::new().read(true));
    let same = again.and_then(|f| fs.fstat(&f)).map(|m| m.id == id);
    format!("reopened through the pidfs root, the same file {same:?}")
}

/// Doors: `os.pidfd_open`, `fs.fstat`, `fs.open_by_handle_at`.
#[test]
#[cfg_attr(miri, ignore = "real pidfds")]
fn a_pidfd_reopens_through_the_pidfs_root_alike() {
    let system = pidfs_reopen(&Host);
    assert_eq!(system, "reopened through the pidfs root, the same file Ok(true)");
    alike(&[system], &[pidfs_reopen(&parts! {})]);
}

/// A socket polled before and after a byte arrives, and a pidfd of a live process, which is not
/// readable: a look, and a wait whose byte is already there.
pub(crate) fn readiness<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let me = os.pidfd_open(os.getpid()).expect("pidfd_open");
    let far = w.clock().now() + Duration::from_secs(60);
    let (a, b) = w.net().unix_seqpacket_pair().expect("unix_seqpacket_pair");
    let before = os.poll(&mut [PollEntry::new(&b, Interest::READABLE)]);
    w.net().send(&a, b"x").expect("send").expect("room");
    let after = os.poll_by(&mut [PollEntry::new(&b, Interest::READABLE)], far).map(|n| n.map(NonZeroUsize::get));
    let alive = os.poll(&mut [PollEntry::new(&me, Interest::READABLE)]);
    let edge = os.poll(&mut [PollEntry::new(&b, Interest::READABLE | Interest::EDGE)]).map_err(|e| e.kind());
    vec![format!("ready before {before:?}, after {after:?}, a live process {alive:?}, edge {edge:?}")]
}

/// Doors: `os.poll`, `os.poll_by`, `net.unix_seqpacket_pair`, `net.send`.
#[test]
#[cfg_attr(miri, ignore = "real polls")]
fn readiness_answers_alike() {
    let system = readiness(&Host);
    assert_eq!(system, ["ready before Ok(None), after Ok(Some(1)), a live process Ok(None), edge Err(InvalidInput)"]);
    alike(&system, &readiness(&parts! {}));
    alike(&system, &readiness(&counted()));
}

/// An eventfd counted up and drained: a read of zero answers nothing yet, a write past the
/// maximum is refused, a wait whose count is already there returns at once, and a write to a
/// memfd is refused, by each write.
pub(crate) fn eventfds<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let far = w.clock().now() + Duration::from_secs(60);
    let fd = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let empty = os.eventfd_read(&fd);
    let added = (os.eventfd_write(&fd, 2), os.eventfd_write_by(&fd, 3, far));
    let taken = os.eventfd_read_by(&fd, far).map(|n| n.map(NonZeroU64::get));
    let max = os.eventfd_write(&fd, u64::MAX).map_err(|e| e.kind());
    let one = os.eventfd(0, EventfdFlags::SEMAPHORE).expect("eventfd");
    os.eventfd_write(&one, 2).expect("write");
    let semaphore = (os.eventfd_read(&one), os.eventfd_read(&one), os.eventfd_read(&one));
    // Two memfds: a handle files its kind at the first check, so a second write asks nothing.
    let memfd = || os.memfd_create(c"no eventfd", MemfdFlags::CLOEXEC).expect("memfd_create");
    let other = (os.eventfd_write(&memfd(), 1).map_err(|e| e.kind()), os.eventfd_write_by(&memfd(), 1, far).map_err(|e| e.kind()));
    vec![
        format!("empty {empty:?}, added {added:?}, taken {taken:?}, max {max:?}"),
        format!("semaphore {semaphore:?}"),
        format!("a memfd {other:?}"),
    ]
}

/// Doors: `os.eventfd`, `os.eventfd_read`, `os.eventfd_read_by`, `os.eventfd_write`,
/// `os.eventfd_write_by`.
#[test]
#[cfg_attr(miri, ignore = "real eventfds")]
fn an_eventfd_counts_alike() {
    let system = eventfds(&Host);
    assert_eq!(
        system,
        [
            "empty Ok(None), added (Ok(Some(())), Ok(Some(()))), taken Ok(Some(5)), max Err(InvalidInput)",
            "semaphore (Ok(Some(1)), Ok(Some(1)), Ok(None))",
            "a memfd (Err(InvalidInput), Err(InvalidInput))",
        ]
    );
    alike(&system, &eventfds(&parts! {}));
    alike(&system, &eventfds(&counted()));
}

/// The machine's facts: the page size, the file-mode mask, a thread's name, its parent's death
/// signal, and (on x86-64) the processor's base features.
pub(crate) fn facts<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let common = [
        format!("page {}", os.page_size()),
        format!("umask {:?}", os.umask().map(|m| m & !0o777 == 0)),
        format!("name {}", shape(&os.prctl_set_name(c"spx-quotes"))),
        format!("long name {:?}", os.prctl_set_name(c"spx-quotes-replay").map_err(|e| e.kind())),
        format!("death signal {}", shape(&os.prctl_set_pdeathsig(None))),
    ];
    #[cfg(target_arch = "x86_64")]
    let arch = Some(format!("sse2 {}", os.cpu_features().has(worldports::CpuFeature::Sse2)));
    #[cfg(not(target_arch = "x86_64"))]
    let arch = None;
    common.into_iter().chain(arch).collect()
}

/// Doors: `os.page_size`, `os.umask`, `os.prctl_set_name`, `os.prctl_set_pdeathsig`,
/// `os.cpu_features`.
#[test]
#[cfg_attr(miri, ignore = "real process calls")]
fn the_machines_facts_answer_alike() {
    let system = thread::spawn(|| facts(&Host)).join().expect("system");
    assert_eq!(system[..4], ["page 4096", "umask Ok(true)", "name ok", "long name Err(InvalidInput)"]);
    alike(&system, &thread::spawn(|| facts(&parts! {})).join().expect("sim"));
    alike(&system, &thread::spawn(|| facts(&counted())).join().expect("over a kernel"));
}

/// Makes a blocking eventfd outside the world.
fn blocking_eventfd() -> OwnedFd {
    // SAFETY: `eventfd` takes no pointer; a non-negative answer is a new descriptor, owned here.
    let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) };
    assert!(raw >= 0, "eventfd: {}", io::Error::last_os_error());
    // SAFETY: `raw` is open and owned by nothing else.
    unsafe { OwnedFd::from_raw_fd(raw) }
}

/// A plain `eventfd_read` never waits, even on a blocking eventfd made outside the world.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_plain_eventfd_read_never_waits_on_a_blocking_eventfd() {
    let os = Host.os();
    let fd = blocking_eventfd();
    assert!(!os.fcntl_getfl(&fd).expect("fcntl_getfl").contains(StatusFlags::NONBLOCK), "made blocking");
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let answer = Host.os().eventfd_read(&fd).map(|n| n.is_none());
        let _ = tx.send(answer);
        fd
    });
    let answer = rx.recv_timeout(Duration::from_secs(2)).expect("the read answered at once");
    assert!(answer.expect("no error"), "nothing yet: `Ok(None)`");
    let fd = reader.join().expect("no panic");
    assert_eq!(os.eventfd_write(&fd, 3).expect("write"), Some(()));
    assert_eq!(os.eventfd_read(&fd).expect("read").map(NonZeroU64::get), Some(3));
}

/// An eventfd the world made, and its duplicates, stay non-blocking: `fcntl_setfl` refuses to
/// clear the flag before any system call, and a memfd's is cleared as asked.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_worlds_eventfd_stays_nonblocking() {
    let os = Host.os();
    let fd = os.eventfd(0, EventfdFlags::default()).expect("eventfd");
    let dup = os.dup(&fd).expect("dup");
    let cloexec = os.dup_cloexec(&fd).expect("dup_cloexec");
    for d in [&fd, &dup, &cloexec] {
        let refused = os.fcntl_setfl(d, StatusFlag::NonBlock, false).map_err(|e| e.kind());
        assert_eq!(refused, Err(io::ErrorKind::InvalidInput));
        assert!(os.fcntl_getfl(d).expect("fcntl_getfl").contains(StatusFlags::NONBLOCK));
        os.fcntl_setfl(d, StatusFlag::NonBlock, true).expect("setting it is no change");
        os.fcntl_setfl(d, StatusFlag::Append, false).expect("another flag is not refused");
    }
    let memfd = os.memfd_create(c"plain", MemfdFlags::CLOEXEC).expect("memfd_create");
    os.fcntl_setfl(&memfd, StatusFlag::NonBlock, true).expect("set");
    os.fcntl_setfl(&memfd, StatusFlag::NonBlock, false).expect("a memfd's flag is the program's");
}

/// The kernel has no per-call no-wait flag for an eventfd write (`RWF_NOWAIT` answers
/// `EOPNOTSUPP`), so a plain `eventfd_write` on a blocking eventfd a library keeps (a
/// `LibraryFd`) can wait while the count is within `n` of its maximum: the one exception to "a
/// plain call never waits" that `Os::eventfd_write` documents. A kernel that gains the flag
/// fails this test, and the write should then pass it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn an_eventfd_write_has_no_per_call_no_wait_flag() {
    let fd = blocking_eventfd();
    let refused = Linux.pwritev2(fd.as_fd(), &[IoSlice::new(&1u64.to_ne_bytes())], None, RwFlags::NOWAIT);
    assert_eq!(refused.map_err(|e| e.raw_os_error()), Err(Some(libc::EOPNOTSUPP)));
}

/// A descriptor adopted from outside (`Os::adopt_fd`) is made non-blocking: a blocking eventfd
/// adopted this way never makes `eventfd_write` wait.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn an_adopted_descriptor_is_made_nonblocking() {
    let os = Host.os();
    let fd = os.adopt_fd(blocking_eventfd()).unwrap_or_else(|back| panic!("adopt_fd: {}", back.error));
    assert!(os.fcntl_getfl(&fd).expect("fcntl_getfl").contains(StatusFlags::NONBLOCK));
    assert_eq!(os.eventfd_write(&fd, u64::MAX - 1).expect("write"), Some(()));
    assert_eq!(os.eventfd_write(&fd, 1).expect("a full count"), None, "nothing yet, at once");
}
