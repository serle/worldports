//! `LibcNet::resolve_by`: one lookup through glibc's asynchronous resolver, waited for until the
//! deadline, refused in a child forked from a process that has started one.

use std::{io, net::SocketAddr, vec::Vec};

use super::LibcNet;
use crate::{
    Kernel,
    linux::net::{NameLookup, free, let_go, may_start},
};
use worldports::{Clock, Timestamp};

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// Looks `host` up, its answers each with `port`: `None` at `deadline`.
    pub(super) fn resolved(&self, host: &str, port: u16, deadline: Timestamp) -> io::Result<Option<Vec<SocketAddr>>> {
        may_start()?;
        let block = NameLookup::new(host, port)?;
        let answer = {
            // SAFETY: `block` is the lookup just made, owned by this call until it is freed or let
            // go below, after this borrow ends.
            let lookup = unsafe { block.as_ref() };
            let answer = self
                .kernel()
                .getaddrinfo_a(lookup)
                .and_then(|()| self.awaited(lookup, deadline))
                .and_then(|done| if done { lookup.answers().map(Some) } else { Ok(None) });
            // A cancelled lookup's status stays running: glibc dropped it, and only
            // `gai_cancel`'s answer says so.
            let held = lookup.running() && !matches!(self.kernel().gai_cancel(lookup), Ok(true));
            (answer, held)
        };
        match answer {
            (answer, false) => {
                // SAFETY: glibc no longer runs the lookup (its own status) or holds it (the
                // Lookups promise: `gai_cancel` answered that it cancelled it), and this call is
                // the block's only owner, its borrow ended.
                unsafe { free(block) };
                answer
            }
            (answer, true) => {
                // SAFETY: as above, but glibc may still run it: the let-go list frees it once
                // its status says it no longer does.
                unsafe { let_go(block) };
                answer
            }
        }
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
