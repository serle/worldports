//! The traits a program needs in scope to call each part's methods, and nothing else:
//! `use worldports::prelude::*;`. Value types (`Timestamp`, `OpenOptions`) are named one by one.

pub use crate::Clock;
#[cfg(feature = "std")]
pub use crate::{
    AtomicFlag, AtomicPointer, AtomicWord, Completion, Env, ForkGuard, Fs, LibraryCallExt, Loader, Mapping, Net, Os, Processes, Random, Shm, ShmRegion, Signals, Threads, World, WorldExt, XdpRx,
    XdpTx, XdpUmem,
};
