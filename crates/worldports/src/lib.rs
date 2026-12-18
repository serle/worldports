//! The `World` contract: one trait that carries every door from a program to the outside world,
//! so the same program runs on the real system in production and on any substitute in a test.
//!
//! A program stores a `W: World` at its root and calls its parts instead of `std` and the system
//! calls: [`World::clock`], [`World::os`], [`World::fs`], [`World::net`], [`World::threads`],
//! [`World::random`], [`World::processes`], [`World::signals`], [`World::env`], [`World::shm`]
//! and [`World::loader`]. This crate holds the traits and the values they pass, and no
//! implementation: a production world, a test double and a deterministic simulator are each
//! another crate's `World`.
//!
//! ```
//! use std::{io, time::Duration};
//!
//! use worldports::{WallClockId, WallTime, prelude::*};
//!
//! /// Returns the age of the SPX quote at `path`, written as `<stamp> <bid> <ask>` by another
//! /// process, by the wall clock, in any world.
//! fn quote_age<W: World>(w: &W, path: &str) -> io::Result<Duration> {
//!     let text = w.fs().read_to_string(path)?;
//!     let stamp = text.split_once(' ').ok_or(io::ErrorKind::InvalidData)?.0;
//!     let at: WallTime = stamp.parse().map_err(|_| io::ErrorKind::InvalidData)?;
//!     Ok(w.os().clock_gettime(WallClockId::Realtime).saturating_since(at))
//! }
//! ```
//!
//! The README tells the whole story: using a world, the parts, and implementing one.
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(unsafe_code)]

extern crate alloc;

#[cfg(all(feature = "std", not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))))]
compile_error!("worldports with the `std` feature builds on Linux (x86_64, aarch64) only; without it, `Clock` and `Timestamp` build on any target");

#[doc(hidden)]
pub mod __private;
mod clock;
#[cfg(feature = "std")]
pub mod conformance;
#[cfg(feature = "std")]
mod kernel;
mod part;
pub mod prelude;
#[cfg(feature = "std")]
mod world;

pub use clock::{Clock, ParseWallTimeError, TickRate, TickRateError, Ticks, Timestamp, WallClockId, WallTime};
#[cfg(feature = "std")]
pub use kernel::{BelowFloor, DeviceFloor, KernelFeature, KernelTooOld, KernelVersion};
pub use part::{MethodBody, Part, PartMethod, Resource, ResourceMethod};
#[cfg(feature = "std")]
pub use world::*;
