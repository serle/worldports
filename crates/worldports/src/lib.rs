#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(all(feature = "std", not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))))]
compile_error!("worldports with the `std` feature builds on Linux (x86_64, aarch64) only; without it, `Clock` and `Timestamp` build on any target");

mod clock;
#[cfg(feature = "std")]
mod kernel;
pub mod prelude;
#[cfg(feature = "std")]
mod world;

pub use clock::{Clock, ParseTimestampError, Timestamp};
#[cfg(feature = "std")]
pub use clock::{ClockJoin, ManualClock, ProcessClock, Spawn, SystemClock};
#[cfg(feature = "std")]
pub use kernel::{KernelTooOld, KernelVersion};
#[cfg(feature = "std")]
pub use world::{DirEntry, Env, FileId, FileKind, Fs, Host, Metadata, Parts, StdEnv, StdFs, World};
