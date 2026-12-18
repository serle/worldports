//! The readiness vocabulary every part shares: what a wait asks for ([`Interest`]), what was ready
//! ([`Readiness`]), one entry of an `Os::poll` ([`PollEntry`]), and how a futex wait ended
//! ([`WaitEnd`]).

use core::fmt;

use crate::world::{AsDescriptor, Descriptors, flags::flag_set};

flag_set! {
    /// What a wait asks for: readable, writable or priority data, with the poller's modifiers
    /// `EDGE` and `ONESHOT`. Level-triggered unless `EDGE` is set.
    ///
    /// `Os::poll` refuses `EDGE` and `ONESHOT` with `InvalidInput`: `ppoll(2)` has no meaning for
    /// them.
    #[derive(Default)]
    Interest(u8) {
        /// Data to read; a pidfd's process has ended; a listener has a connection waiting.
        READABLE = 1;
        /// Writing would not wait.
        WRITABLE = 2;
        /// Urgent data, or a state change (`POLLPRI`, `EPOLLPRI`).
        PRIORITY = 4;
        /// Edge-triggered: reported once per change, not while it holds (`EPOLLET`).
        EDGE = 8;
        /// Reported once, then disarmed until modified (`EPOLLONESHOT`).
        ONESHOT = 16;
    }
}

flag_set! {
    /// What was ready: a poll entry's or a poller event's answer.
    ///
    /// A world builds one with [`Readiness::from_bits_truncate`] or `|`.
    #[derive(Default)]
    Readiness(u8) {
        /// Data to read, or the peer's orderly close to read.
        READABLE = 1;
        /// Writing would not wait.
        WRITABLE = 2;
        /// Urgent data, or a state change.
        PRIORITY = 4;
        /// An error is pending on the descriptor (`POLLERR`).
        ERROR = 8;
        /// Both directions are closed (`POLLHUP`).
        HANGUP = 16;
        /// The peer closed its writing end (`POLLRDHUP`).
        READ_CLOSED = 32;
    }
}

/// One descriptor of an `Os::poll`: what it waits for ([`PollEntry::interest`]), and after the
/// call what was ready ([`PollEntry::readiness`]).
///
/// It borrows its resource as `&(dyn AsDescriptor<P> + Sync)`, so one list mixes a file, a pidfd
/// and a socket, and a future holding the list across an `.await` stays `Send`. A single-issuer
/// ring is not `Sync`, so it is waited for through a poller ([`Os::poller_add`](crate::Os::poller_add)).
///
/// ```
/// use worldports::{AsDescriptor, Descriptors, Interest, LibraryFd, PollEntry, Readiness};
///
/// /// A part whose resources are numbered.
/// struct Numbered;
/// impl Descriptors for Numbered {
///     type Descriptor<'a> = u32;
///     fn library_descriptor(_: &LibraryFd<'_>) -> u32 {
///         u32::MAX
///     }
/// }
/// struct Feed(u32);
/// impl AsDescriptor<Numbered> for Feed {
///     fn as_descriptor(&self) -> u32 {
///         self.0
///     }
/// }
///
/// let spx = Feed(7);
/// let mut entry = PollEntry::<Numbered>::new(&spx, Interest::READABLE);
/// assert_eq!(entry.descriptor().as_descriptor(), 7);
/// entry.readiness = Readiness::READABLE; // what a world's `poll` does
/// assert!(entry.readiness.contains(Readiness::READABLE));
/// ```
pub struct PollEntry<'a, P: Descriptors + ?Sized> {
    fd: &'a (dyn AsDescriptor<P> + Sync),
    /// What the entry waits for.
    pub interest: Interest,
    /// What the last poll found ready: empty before one, and when nothing was.
    pub readiness: Readiness,
}

impl<'a, P: Descriptors + ?Sized> PollEntry<'a, P> {
    /// Returns an entry waiting on `fd` for `interest`.
    #[must_use]
    pub fn new(fd: &'a (dyn AsDescriptor<P> + Sync), interest: Interest) -> Self {
        Self {
            fd,
            interest,
            readiness: Readiness::empty(),
        }
    }
    /// Returns the resource the entry waits on: for a world's own `poll`.
    #[must_use]
    pub fn descriptor(&self) -> &'a (dyn AsDescriptor<P> + Sync) {
        self.fd
    }
}

impl<P: Descriptors + ?Sized> fmt::Debug for PollEntry<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PollEntry")
            .field("interest", &self.interest)
            .field("readiness", &self.readiness)
            .finish_non_exhaustive()
    }
}

/// How a futex wait answered before its deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WaitEnd {
    /// A wake arrived (or, as the kernel allows, the wait ended spuriously).
    Woken,
    /// The word was not the expected value, so the wait did not start.
    Changed,
    /// A signal interrupted the wait.
    Interrupted,
}

/// The caller's number for a descriptor added to a poller, which the poller's events give back as
/// given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Token(pub u64);

/// One ready descriptor from `Os::poller_wait`: the caller's token, and what was ready.
///
/// ```
/// use worldports::{Event, Readiness, Token};
///
/// let mut events = [Event::EMPTY; 64];
/// events[0] = Event::new(Token(7), Readiness::READABLE);
/// assert_eq!((events[0].token(), events[0].readiness()), (Token(7), Readiness::READABLE));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Event {
    token: Token,
    readiness: Readiness,
}

impl Event {
    /// An event of token 0 with nothing ready: to size the caller's array, `[Event::EMPTY; 64]`.
    pub const EMPTY: Self = Self {
        token: Token(0),
        readiness: Readiness::empty(),
    };

    /// Returns the event of `token` with `readiness`: for a world's own poller.
    #[must_use]
    pub const fn new(token: Token, readiness: Readiness) -> Self {
        Self { token, readiness }
    }

    /// Returns the token the descriptor was added with.
    #[must_use]
    pub const fn token(&self) -> Token {
        self.token
    }

    /// Returns what was ready.
    #[must_use]
    pub const fn readiness(&self) -> Readiness {
        self.readiness
    }
}
