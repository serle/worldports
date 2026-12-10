//! `LibcNet::resolve_by`: one lookup through glibc's asynchronous resolver, waited for until the
//! deadline, refused in a child forked from a process that has started one.

use core::ptr::NonNull;
use std::{io, net::SocketAddr, sync::OnceLock, vec::Vec};

use super::LibcNet;
use crate::{
    HostForkGuard, Kernel,
    linux::net::{NameLookup, let_go, release},
};
use worldports::{Clock, ForkGuard, Forked, Timestamp};

/// The fork guard of the process that started the first lookup: in a child forked from it, glibc's
/// resolver lock may be held for good, so no lookup is started.
static RESOLVER: OnceLock<HostForkGuard> = OnceLock::new();

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// Looks `host` up, its answers each with `port`: `None` at `deadline`.
    pub(super) fn resolved(&self, host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>> {
        if RESOLVER.get().is_some_and(ForkGuard::is_forked) {
            return Err(io::Error::other(Forked));
        }
        let block = NameLookup::new(host, port)?;
        RESOLVER.get_or_init(HostForkGuard::new);
        // SAFETY: `block` is the lookup just made; both its shares are this call's until glibc
        // takes the notification's.
        let lookup = unsafe { block.as_ref() };
        if let Err(e) = self.kernel().getaddrinfo_a(lookup) {
            // SAFETY: glibc did not take the lookup, so no notification will come: this call
            // holds both shares and drops them.
            unsafe { drop_both(block) };
            return Err(e);
        }
        let answer = match self.awaited(lookup, deadline) {
            Ok(true) => lookup.answers().map(Some),
            Ok(false) => Ok(None),
            Err(e) => Err(e),
        };
        if !matches!(answer, Ok(Some(_))) && matches!(self.kernel().gai_cancel(lookup), Ok(true)) {
            // SAFETY: glibc cancelled the lookup, so no notification will come: this call holds
            // both shares and drops them.
            unsafe { drop_both(block) };
        } else {
            // SAFETY: the notification holds its own share; this call drops its one.
            unsafe { let_go(block) };
        }
        answer
    }

    /// Waits for `lookup` until `deadline`: `true` once it is done.
    fn awaited(&self, lookup: &NameLookup, deadline: Timestamp) -> io::Result<bool> {
        loop {
            if self.os.passed(deadline) {
                return Ok(false);
            }
            if self.kernel().gai_suspend(lookup, self.os.left(deadline))? {
                return Ok(true);
            }
        }
    }
}

/// Drops both shares of a lookup glibc will never notify.
///
/// # Safety
/// `block` is live, and the caller holds both its shares.
unsafe fn drop_both(block: NonNull<NameLookup>) {
    // SAFETY: the caller holds both shares; the first drop leaves the second.
    unsafe { release(block) };
    // SAFETY: as above: the last share.
    unsafe { release(block) };
}
