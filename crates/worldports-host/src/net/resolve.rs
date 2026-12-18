//! Name lookups through glibc's asynchronous resolver: one waited for until a deadline
//! (`resolve_by`), or started and then asked for its answer (`resolve_start`), each refused in a
//! child forked from a process that has started one.

use core::{fmt, ptr::NonNull};
use std::{io, net::SocketAddr, vec::Vec};

use super::LibcNet;
use crate::{
    HostForkGuard, Kernel, Linux,
    kernel::released,
    linux::net::{NameLookup, free, let_go, may_start},
};
use worldports::{Clock, ForkGuard, Forked, Timestamp};

/// One lookup's block, this value's until [`Block::end`]: a drop alone frees nothing.
struct Block(NonNull<NameLookup>);

// SAFETY: the value is its block's only owner, and a `NameLookup` is `Send`.
unsafe impl Send for Block {}
// SAFETY: a shared reference gives out only `&NameLookup`, which is `Sync`.
unsafe impl Sync for Block {}

impl Block {
    /// Returns the lookup.
    fn get(&self) -> &NameLookup {
        // SAFETY: the block is live and this value's until `end`, which takes the value.
        unsafe { self.0.as_ref() }
    }

    /// Frees the lookup if glibc is done with it or cancels it now, and otherwise lets it go, to
    /// be freed once it ends: what `gai_cancel` answered, when it was asked.
    fn end<K: Kernel>(self, kernel: &K) -> io::Result<()> {
        let lookup = self.get();
        // A cancelled lookup's status stays running: glibc dropped it, and only `gai_cancel`'s
        // answer says so.
        let cancelled = if lookup.running() { kernel.gai_cancel(lookup) } else { Ok(true) };
        if matches!(cancelled, Ok(true)) {
            // SAFETY: glibc no longer runs the lookup (its own status) or holds it (the Lookups
            // promise: `gai_cancel` answered that it cancelled it), and this value, the block's
            // only owner, ends here with no reference into it.
            unsafe { free(self.0) };
        } else {
            // SAFETY: as above, but glibc may still run it: the let-go list frees it once its
            // status says it no longer does.
            unsafe { let_go(self.0) };
        }
        cancelled.map(drop)
    }
}

/// A name lookup `resolve_start` started, through glibc's resolver.
///
/// Its drop frees it if it has ended, and otherwise cancels it, or leaves it to a later lookup's
/// to free when glibc has begun it: [`NetStats::resolve_leaks`](worldports::NetStats) counts
/// those. Dropped in a forked child, which has no resolver thread, it does nothing.
pub struct LibcLookup<K: Kernel = Linux> {
    /// `None` once the drop has ended it.
    block: Option<Block>,
    guard: HostForkGuard,
    kernel: K,
}

impl<K: Kernel> fmt::Debug for LibcLookup<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("LibcLookup").field(&self.block.as_ref().map(Block::get)).finish()
    }
}

impl<K: Kernel> LibcLookup<K> {
    /// `resolve`: the addresses, or `None` while glibc runs the lookup.
    pub(super) fn answered(&self) -> io::Result<Option<Vec<SocketAddr>>> {
        if self.guard.is_forked() {
            return Err(io::Error::other(Forked));
        }
        match self.block.as_ref().map(Block::get) {
            Some(lookup) if !lookup.running() => lookup.answers().map(Some),
            _ => Ok(None),
        }
    }
}

impl<K: Kernel> Drop for LibcLookup<K> {
    fn drop(&mut self) {
        let Some(block) = self.block.take().filter(|_| !self.guard.is_forked()) else { return };
        let detail = std::format!("{:?}", block.get());
        released(&self.kernel, "LibcLookup::drop", false, &|f| f.write_str(&detail), || block.end(&self.kernel));
    }
}

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// Looks `host` up, its answers each with `port`: `None` at `deadline`.
    pub(super) fn resolved(&self, host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>> {
        may_start()?;
        let block = Block(NameLookup::new(host, port)?);
        let lookup = block.get();
        let answer = self
            .kernel()
            .getaddrinfo_a(lookup)
            .and_then(|()| self.awaited(lookup, deadline))
            .and_then(|done| if done { lookup.answers().map(Some) } else { Ok(None) });
        // The lookup's answer is the call's; a refused cancel lets the lookup go.
        let _ = block.end(self.kernel());
        answer
    }

    /// `resolve_start`: the lookup handed to glibc.
    pub(super) fn resolve_started(&self, host: &str, port: u16) -> io::Result<LibcLookup<K>> {
        may_start()?;
        let block = Block(NameLookup::new(host, port)?);
        if let Err(e) = self.kernel().getaddrinfo_a(block.get()) {
            // As above: a start that answered `Err` may have started it all the same.
            let _ = block.end(self.kernel());
            return Err(e);
        }
        Ok(LibcLookup {
            block: Some(block),
            guard: HostForkGuard::new(),
            kernel: self.kernel().clone(),
        })
    }

    /// Waits for `lookup` until `deadline`: `true` once glibc reports it no longer running,
    /// `false` at the deadline. The status decides, never `gai_suspend`'s answer. The deadline
    /// is read first, so a deadline already passed answers `false` even for a lookup glibc
    /// finished at once from the hosts file. A wait that reaches the deadline is followed by one
    /// last look at the status, so a lookup that ended as the wait did answers `true`.
    fn awaited(&self, lookup: &NameLookup, deadline: Timestamp) -> io::Result<bool> {
        let mut passed = self.os.passed(deadline);
        if passed {
            return Ok(false);
        }
        loop {
            if !lookup.running() {
                return Ok(true);
            }
            if passed {
                return Ok(false);
            }
            self.kernel().gai_suspend(lookup, self.os.left(deadline))?;
            passed = self.os.passed(deadline);
        }
    }
}
