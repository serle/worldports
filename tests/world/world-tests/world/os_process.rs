//! Conformance of the process, descriptor, scheduling and wait calls: each case returns a
//! world's answers, compared by what holds on every machine (an answer's shape, a set-then-get
//! round trip, an identity's consistency), on `Host` and on `parts! {}`.

use std::{
    cmp::Ordering,
    ffi::{c_int, c_void},
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    ptr,
    sync::atomic::{self, AtomicU32, AtomicU64},
    thread,
};

use worldports::{
    AsDescriptor, FileHandle, GetrandomFlags, MapFlags, MemfdFlags, OpenOptions, PollFd, PollFlags, Prot, Rlimit, RlimitResource, SchedPolicy, Signal, WaitResult, Watched, World, prelude::*,
};
use worldports_host::{Host, LibcOs, parts};

use crate::{alike, kernel::counted, shape};

const PAGE: usize = 4096;

/// Identities: a PID, its parent, a thread id, a pidfd of itself, a null signal to itself.
pub(crate) fn identity<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let me = os.getpid();
    vec![
        format!("main thread is the process {}", os.gettid() == me),
        format!("parent differs {}", os.getppid() != me),
        format!("pidfd {}", shape(&os.pidfd_open(me))),
        format!("signal 0 {}", shape(&os.kill(me, Signal::NONE))),
        format!("uid and euid agree {}", os.getuid() == os.geteuid()),
        format!("uname Linux {:?}", os.uname().map(|u| u.sysname)),
    ]
}

/// Doors: `os.getpid`, `os.getppid`, `os.gettid`, `os.pidfd_open`, `os.kill`, `os.geteuid`, `os.getuid`, `os.uname`.
#[test]
#[cfg_attr(miri, ignore = "real process calls")]
fn identities_answer_alike() {
    // A test thread is not the main thread: run on a fresh one whose own tid is checked.
    let sys = thread::spawn(|| identity(&Host)).join().expect("system");
    let sim = thread::spawn(|| identity(&parts! {})).join().expect("sim");
    alike(&sys, &sim);
    alike(&sys, &thread::spawn(|| identity(&counted())).join().expect("over a kernel"));
}

/// Descriptors: a memfd duplicated both ways, its flags, `kcmp` of the copies, a close.
pub(crate) fn descriptors<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let fd = os.memfd_create(c"fds", MemfdFlags::CLOEXEC).expect("memfd_create");
    let a = os.dup(&fd).expect("dup");
    let b = os.dup_cloexec(&fd).expect("dup_cloexec");
    vec![
        format!("dup keeps no cloexec {:?}", os.fcntl_getfd(&a).map(|f| f & libc::FD_CLOEXEC)),
        format!("dup_cloexec sets it {:?}", os.fcntl_getfd(&b).map(|f| f & libc::FD_CLOEXEC)),
        format!("access mode {:?}", os.fcntl_getfl(&a).map(|f| f & libc::O_ACCMODE)),
        format!("same file {:?}", os.kcmp_file(&a, &b).map(|o| o == Ordering::Equal)),
        format!("close {}", shape(&os.close(a))),
        format!("close {}", shape(&os.close(b))),
    ]
}

/// Doors: `os.dup`, `os.dup_cloexec`, `os.fcntl_getfd`, `os.fcntl_getfl`, `os.kcmp_file`, `os.close`.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn descriptors_answer_alike() {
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

/// Waits whose condition already holds return at once; a wake with no waiter wakes none.
fn waits<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let word = AtomicU32::new(1);
    let wide = AtomicU64::new(1);
    os.spin_wait(&word, 0);
    os.spin_wait64(&wide, 0);
    os.spin_until(&[Watched::from(&word)], || true);
    let mut buf = [0u8; 16];
    vec![
        format!("changed {:?}", os.futex_wait(&word, 0, None) == WaitResult::Changed),
        format!("woke {}", os.futex_wake(&word, 1)),
        format!("random {:?}", os.getrandom(&mut buf, GetrandomFlags::empty())),
    ]
}

/// Doors: `os.futex_wait`, `os.futex_wake`, `os.spin_wait`, `os.spin_wait64`, `os.spin_until`, `os.getrandom`.
#[test]
#[cfg_attr(miri, ignore = "real futex calls")]
fn waits_answer_alike() {
    alike(&waits(&Host), &waits(&parts! {}));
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
    let exited = os.waitpid_wall(pid);
    let stored = word.load(atomic::Ordering::SeqCst);
    // SAFETY: as above; `fault` touches nothing of the caller's.
    let pid = unsafe { os.clone_vm(fault, ptr::null_mut(), &stack, Default::default()) }.expect("clone_vm");
    let signalled = os.waitpid_wall(pid);
    vec![format!("{exited:?} stored {stored}"), format!("{signalled:?}")]
}

/// Doors: `os.clone_vm`, `os.waitpid_wall`.
#[test]
#[cfg_attr(miri, ignore = "real clone and wait")]
fn a_helper_shares_memory_and_is_reaped_alike() {
    let system = helpers(&Host);
    assert_eq!(system, ["Ok(Exited(7)) stored 1", "Ok(Signalled(Signal(9)))"]);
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
/// readable: with no wait (the deadline now), and with none (no deadline, a byte ready).
pub(crate) fn readiness<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let me = os.pidfd_open(os.getpid()).expect("pidfd_open");
    let now = Some(w.clock().now());
    let (a, b) = os.unix_pair().expect("unix_pair");
    let before = os.poll(&mut [PollFd::new(&b, PollFlags::IN)], now);
    os.send_fds(&a, &[], b"x").expect("send");
    let after = os.poll(&mut [PollFd::new(&b, PollFlags::IN)], None);
    let alive = os.poll(&mut [PollFd::new(&me, PollFlags::IN)], now);
    vec![format!("ready before {before:?}, after {after:?}, a live process {alive:?}")]
}

/// Doors: `os.poll`, `os.unix_pair`, `os.send_fds`.
#[test]
#[cfg_attr(miri, ignore = "real polls")]
fn readiness_answers_alike() {
    let system = readiness(&Host);
    assert_eq!(system, ["ready before Ok(0), after Ok(1), a live process Ok(0)"]);
    alike(&system, &readiness(&parts! {}));
    alike(&system, &readiness(&counted()));
}
