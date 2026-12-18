//! Conformance of `Reach` and the device floor: which worlds reach a real device, and what a
//! world on a device's floor answers for the calls above it.
//!
//! The cases: `reach` (`fs.reach`, `reaches_real_device`) and `device_floor`.

use std::{
    env, fs as std_fs,
    io::{self, ErrorKind, IoSlice},
    os::fd::OwnedFd,
    process,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use worldports::{
    BelowFloor, Clock, Descriptors, DeviceFloor, FallocateFlags, Fs, KernelFeature, KernelVersion, LibraryFd, Never, OpenOptions, Os, Reach, RwFlags, Scheduled, StatxMask, Threads, Tid, World,
    reaches_real_device,
};
use worldports_host::{DeviceLinux, Host, Kernel, Linux, RawCall, SiteObserver, SystemClock, foreign_part, parts};

use crate::mixed::MixFs;

/// A simulator's kernel: it reaches no device, and so admits no real call.
#[derive(Clone, Copy, Debug, Default)]
struct SimKernel;

impl SiteObserver for SimKernel {}

// SAFETY: every call is refused by `admits_real` before it is made.
unsafe impl Kernel for SimKernel {
    // SAFETY: no call through `SimKernel` runs, so none reaches a device.
    const REACH: Reach = unsafe { Reach::simulated_by::<Self>() };
    fn admits_real(&self, _: RawCall) -> bool {
        false
    }
}

/// A kernel that copies the simulator's claim in safe code: the claim names `SimKernel`, not it.
#[derive(Clone, Copy, Debug, Default)]
struct Copying;

impl SiteObserver for Copying {}

// SAFETY: every call is the real one.
unsafe impl Kernel for Copying {
    const REACH: Reach = SimKernel::REACH;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
}

/// The calls for a thread's pidfd a [`FloorCounting`] kernel saw.
static THREAD_PIDFDS: AtomicU32 = AtomicU32::new(0);

/// The BlueField floor's kernel, counting its calls for a thread's pidfd: the floor has none, so
/// a spawn makes none.
#[derive(Clone, Copy, Debug, Default)]
struct FloorCounting;

impl SiteObserver for FloorCounting {}

// SAFETY: every call is the real one; only the floor differs, and a pidfd call is counted first.
unsafe impl Kernel for FloorCounting {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn floor(&self) -> KernelVersion {
        DeviceFloor::BLUEFIELD.version
    }
    fn pidfd_open_thread(&self, tid: Tid) -> io::Result<OwnedFd> {
        THREAD_PIDFDS.fetch_add(1, Ordering::Relaxed);
        Linux.pidfd_open_thread(tid)
    }
}

/// On a floor without thread pidfds, a spawn asks for none and its join takes the no-pidfd path.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn a_spawn_below_the_thread_pidfd_floor_opens_no_pidfd() {
    let w = Host::with_kernel(FloorCounting);
    let mut h = w.threads().spawn("spx-floor", || {}).expect("spawn");
    let joined = w.threads().join_by(&mut h, SystemClock.now() + Duration::from_secs(5)).expect("no error").expect("in time");
    assert!(joined.is_ok());
    assert_eq!(THREAD_PIDFDS.load(Ordering::Relaxed), 0, "no thread pidfd below the floor");
}

/// A files part that returns another part's claim in safe code.
#[derive(Clone, Debug, Default)]
struct Borrowed(MixFs);

impl Descriptors for Borrowed {
    type Descriptor<'a> = ();
    fn library_descriptor(_: &LibraryFd<'_>) {}
}

foreign_part! { part: Borrowed, resources: [] }

impl<T: Threads> Scheduled<T> for Borrowed {}

impl Fs for Borrowed {
    type File = Never;
    type Dir = Never;
    fn reach(&self) -> Reach {
        self.0.reach()
    }
}

#[test]
fn reach() {
    assert!(reaches_real_device(&Host), "the host's storage is the machine's");
    let sim = Host::with_kernel(SimKernel);
    assert!(!reaches_real_device(&sim), "a world over a simulated kernel claims simulated");
    let refused = sim.fs().read_to_string("/proc/self/stat").unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Unsupported, "and makes no real file call");
    assert!(reaches_real_device(&Host::with_kernel(Copying)), "a copied kernel claim answers real");
    assert!(!reaches_real_device(&parts! { fs: MixFs::default() }), "an in-memory part claims simulated");
    assert!(reaches_real_device(&parts! { fs: Borrowed::default() }), "a part returning another's claim answers real");
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn device_floor() {
    let w = Host::with_kernel(DeviceLinux::on(DeviceFloor::BLUEFIELD));
    let path = env::temp_dir().join(format!("spx-floor-{}", process::id()));
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    let f = w.fs().open(&path, &opts).expect("open");
    let below = |r: io::Result<()>| r.err().as_ref().and_then(BelowFloor::of).map(|b| (b.feature, b.floor));
    let six_eight = KernelVersion::new(6, 8);
    let atomic = w.fs().write_at_with(&f, &[IoSlice::new(&[0; 4096])], 0, RwFlags::ATOMIC).map(drop);
    assert_eq!(below(atomic), Some((KernelFeature::AtomicWrite, six_eight)));
    let zeroes = w.fs().fallocate(&f, FallocateFlags::WRITE_ZEROES, 0, 4096);
    assert_eq!(below(zeroes), Some((KernelFeature::WriteZeroes, six_eight)));
    assert_eq!(w.fs().write_at_with(&f, &[IoSlice::new(b"5912.25")], 0, RwFlags::default()).expect("a plain write"), 7);
    let pidfd = w.os().pidfd_open(w.os().getpid()).expect("pidfd_open");
    let identity = w.fs().statx(&pidfd, StatxMask::INO).map(drop);
    assert_eq!(below(identity), Some((KernelFeature::PidfsIdentity, six_eight)), "a pidfd names no process below pidfs");
    assert!(w.fs().statx(&f, StatxMask::INO).is_ok(), "a file's statx is answered");
    let counter = w.os().eventfd(0, worldports::EventfdFlags::empty()).expect("eventfd");
    assert!(w.fs().statx(&counter, StatxMask::INO).is_ok(), "another anonymous inode is no pidfd");
    assert!(
        Host.fs().statx(&Host.os().pidfd_open(Host.os().getpid()).expect("pidfd_open"), StatxMask::INO).is_ok(),
        "on the floor it is answered"
    );
    let _ = std_fs::remove_file(&path);

    let ran = Arc::new(AtomicU32::new(0));
    let theirs = Arc::clone(&ran);
    let mut h = w.threads().spawn("spx-device", move || theirs.store(1, Ordering::Release)).expect("spawn works with no thread pidfd");
    let joined = w.threads().join_by(&mut h, SystemClock.now() + Duration::from_secs(5)).expect("no error").expect("in time");
    assert!(joined.is_ok() && ran.load(Ordering::Acquire) == 1);
}
