//! `LibcSubscription`: a claimed slot of the signal table, read through the slot's eventfd.

use core::{fmt, mem, num::NonZeroU32};
use std::{
    io,
    os::fd::{BorrowedFd, RawFd},
};

use worldports::{ForkGuard, Forked, Leak, Signal};

use super::{handler, table};
use crate::{HostDescriptor, HostForkGuard, Kernel, Leaked, Linux, descriptor::StaysNonblocking};

/// A subscription of [`LibcSignals`](struct@crate::LibcSignals): a claimed slot of the
/// process's signal table, readable through the slot's eventfd while a delivery waits.
///
/// Dropping it frees the slot; the eventfd stays open for the next claim, since a handler may
/// still be writing it. In a forked child an inherited subscription answers `Forked`, names no
/// descriptor, and its drop does nothing.
pub struct LibcSubscription<K: Kernel = Linux> {
    slot: usize,
    sig: Signal,
    generation: u32,
    fd: RawFd,
    guard: HostForkGuard,
    kernel: K,
}

impl<K: Kernel> LibcSubscription<K> {
    /// The claim of `slot` for `sig` under `generation`, read through the published eventfd `fd`.
    pub(super) const fn new(slot: usize, sig: Signal, generation: u32, fd: RawFd, guard: HostForkGuard, kernel: K) -> Self {
        Self {
            slot,
            sig,
            generation,
            fd,
            guard,
            kernel,
        }
    }

    /// `Forked` in a forked child, where the slot and the eventfd are the parent's.
    pub(super) fn unforked(&self) -> io::Result<()> {
        if self.guard.is_forked() { Err(io::Error::other(Forked)) } else { Ok(()) }
    }

    /// The slot's eventfd, in the process that claimed it.
    pub(super) fn eventfd(&self) -> io::Result<BorrowedFd<'_>> {
        self.unforked()?;
        // SAFETY: the number the slot published, an eventfd the table never closes in this
        // process (not forked: checked above), so it is open for as long as `self` lives.
        Ok(unsafe { BorrowedFd::borrow_raw(self.fd) })
    }

    /// Takes the deliveries counted since the last take, after the caller drained the eventfd.
    pub(super) fn take(&self) -> Option<NonZeroU32> {
        table::take(&handler::slots()[self.slot], self.sig.raw(), self.generation)
    }

    /// The descriptor `Host`'s parts read: the eventfd, or none in a forked child.
    pub(crate) fn host_descriptor(&self) -> HostDescriptor<'_> {
        self.eventfd().map_or(HostDescriptor::FOREIGN, |fd| HostDescriptor::keeping(fd, StaysNonblocking::Free))
    }
}

impl<K: Kernel> fmt::Debug for LibcSubscription<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibcSubscription({} slot {} fd {})", self.sig, self.slot, self.fd)
    }
}

impl<K: Kernel> Drop for LibcSubscription<K> {
    fn drop(&mut self) {
        if !self.guard.is_forked() {
            table::release(&handler::slots()[self.slot], self.sig.raw(), self.generation);
        }
    }
}

impl<K: Kernel> Leak for LibcSubscription<K> {
    /// Tells the kernel the subscription is kept ([`Kernel::leak`]), then forgets it: its slot
    /// stays claimed for the rest of the process.
    #[track_caller]
    fn leak(self) {
        if let Ok(fd) = self.eventfd() {
            self.kernel.leak(Leaked::Subscription { signal: self.sig, eventfd: fd });
        }
        mem::forget(self);
    }
}
