#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
compile_error!("worldports-host builds on Linux (x86_64, aarch64) only: it is the reference implementation on the real kernel");

mod clock;
#[cfg(feature = "test_util")]
#[cfg_attr(docsrs, doc(cfg(feature = "test_util")))]
pub mod conformance;
mod descriptor;
mod env;
mod foreign;
mod fork;
mod fs;
mod host;
mod kept;
mod kernel;
mod linux;
mod live;
mod loader;
mod net;
#[cfg(feature = "test_util")]
mod observer;
mod os;
mod parts;
mod processes;
mod random;
mod sandbox;
mod shm;
mod signals;
mod threads;
mod told_clock;

#[cfg(feature = "tokio")]
pub use clock::TokioClock;
pub use clock::{ManualClock, ProcessClock, SystemClock};
pub use descriptor::HostDescriptor;
pub use env::StdEnv;
pub use fork::HostForkGuard;
pub use fs::{StdDir, StdFs};
pub use host::Host;
pub use kernel::{DeviceLinux, Fcntl, Kernel, Leaked, Linux, OfdCommand, Prctl, RAW_CALLS, RawCall, RawCalls, RefusedCall, SiteObserver, StartupError, TypedCall, running_kernel};
pub use linux::net::{NameLookup, XdpRing};
pub use linux::os::{CqRingOffsets, EpollCtl, RingMemory, RingParams, RingRegister, SqRingOffsets, ZcrxAreaRequest, ZcrxRegistered, ZcrxRequest};
pub use live::Live;
pub use loader::DlLoader;
pub use net::{
    LibcLookup, LibcNet, LibcPhc, LibcReceivedFd, LibcReceivedSocket, LibcTcpListener, LibcTcpStream, LibcUdpSocket, LibcUnixSeqpacket, LibcUnixSeqpacketListener, LibcUnixStream,
    LibcUnixStreamListener, LibcXdpRx, LibcXdpTx, LibcXdpUmem,
};
#[cfg(feature = "test_util")]
pub use observer::{Ended, Observed, Observer};
pub use os::{LibcCompletion, LibcFd, LibcMapping, LibcOs, LibcPidfd, LibcPoller, LibcRing};
pub use parts::Parts;
pub use processes::{LibcChild, LibcPipeReader, LibcPipeWriter, LibcProcesses, SpawnPlan};
pub use random::LibcRandom;
pub use sandbox::Sandbox;
pub use shm::{PosixRegion, PosixShm};
pub use signals::{LibcSignals, LibcSubscription};
pub use threads::{LibcBarrier, LibcCondvar, LibcJoinHandle, LibcMutex, LibcMutexGuard, LibcThread, LibcThreads};
pub use told_clock::ToldClock;

#[doc(hidden)]
pub use forkserver as __forkserver;
#[doc(hidden)]
pub use worldports as __worldports;
