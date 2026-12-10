//! The values of `Os::poll`: a resource and the readiness asked of it.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::fmt;

use crate::world::{AsDescriptor, Descriptors, flags::flag_set};

flag_set! {
    /// What a descriptor is polled for, and what `poll` reports of it.
    ///
    /// `poll(2)`'s `events` and `revents`.
    #[derive(Default)]
    PollFlags(i16) {
        /// Data to read; a pidfd's process has exited (`POLLIN`).
        IN = 1;
        /// Urgent data, or a state change (`POLLPRI`).
        PRI = 2;
        /// Writing will not block (`POLLOUT`).
        OUT = 4;
        /// The peer closed its end of a stream socket (`POLLRDHUP`).
        RDHUP = 0x2000;
        /// An error condition; reported, never asked (`POLLERR`).
        ERR = 8;
        /// Hang up; reported, never asked (`POLLHUP`).
        HUP = 0x10;
        /// The descriptor is not open; reported, never asked (`POLLNVAL`).
        NVAL = 0x20;
    }
}

/// One resource `Os::poll` waits on: the readiness asked, and after the call the readiness found.
///
/// It holds what part `P` reads from the resource, borrowed for the call, so a list may mix a
/// file, a pidfd and a socket: each converts to the same part's descriptor.
///
/// ```
/// use worldports::{AsDescriptor, Descriptors, PollFd, PollFlags};
///
/// /// A part whose resources are numbered.
/// struct Numbered;
/// impl Descriptors for Numbered {
///     type Descriptor<'a> = u32;
/// }
/// struct Feed(u32);
/// impl AsDescriptor<Numbered> for Feed {
///     fn as_descriptor(&self) -> u32 {
///         self.0
///     }
/// }
///
/// let spx = Feed(7);
/// let mut entry = PollFd::<Numbered>::new(&spx, PollFlags::IN);
/// assert_eq!(*entry.descriptor(), 7);
/// entry.set_revents(PollFlags::IN); // what a world's `poll` does
/// assert_eq!(entry.revents(), PollFlags::IN);
/// ```
pub struct PollFd<'a, P: Descriptors + ?Sized + 'a> {
    descriptor: P::Descriptor<'a>,
    events: PollFlags,
    revents: PollFlags,
}

impl<'a, P: Descriptors + ?Sized + 'a> PollFd<'a, P> {
    /// Returns an entry polling `resource` for `events`.
    #[must_use]
    pub fn new(resource: &'a (impl AsDescriptor<P> + ?Sized), events: PollFlags) -> Self {
        Self {
            descriptor: resource.as_descriptor(),
            events,
            revents: PollFlags::empty(),
        }
    }
    /// Returns an entry polling `resource` for data to read ([`PollFlags::IN`]): a pidfd is
    /// readable once its process has exited.
    #[must_use]
    pub fn readable(resource: &'a (impl AsDescriptor<P> + ?Sized)) -> Self {
        Self::new(resource, PollFlags::IN)
    }
    /// Returns the readiness the last `poll` found (empty before one).
    #[must_use]
    pub const fn revents(&self) -> PollFlags {
        self.revents
    }
    /// Returns the readiness asked.
    #[must_use]
    pub const fn events(&self) -> PollFlags {
        self.events
    }
    /// Returns what the part reads from the resource.
    #[must_use]
    pub const fn descriptor(&self) -> &P::Descriptor<'a> {
        &self.descriptor
    }
    /// Records the readiness a `poll` found: a world's `poll` calls it on each entry.
    pub const fn set_revents(&mut self, revents: PollFlags) {
        self.revents = revents;
    }
}

impl<'a, P: Descriptors + ?Sized + 'a> fmt::Debug for PollFd<'a, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PollFd").field("events", &self.events).field("revents", &self.revents).finish_non_exhaustive()
    }
}
