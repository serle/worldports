//! The traits a program needs in scope to call each part's methods, and nothing else:
//! `use worldports::prelude::*;`. Concrete types (`Host`, `Timestamp`, `ManualClock`) are
//! named one by one.

pub use crate::Clock;
#[cfg(feature = "std")]
pub use crate::{Env, Fs, Spawn, World};
