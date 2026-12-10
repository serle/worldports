//! The raw-call layer: one function per system call, used by `Host`'s parts, and private to them.

pub(crate) mod fs;
pub(crate) mod loader;
pub(crate) mod net;
pub(crate) mod os;
pub(crate) mod shm;
pub(crate) mod signal;
pub(crate) mod spawn;
pub(crate) mod storage;
