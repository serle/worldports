//! `Os`'s waits on words, `poll`, and the readiness driver.

/// Expands to `Os`'s waits on words, `poll`, and the poller.
macro_rules! wait_calls {
    () => {
        // ------------------------------------------------------------------ waits on words

        /// Waits while `*word == expected`, until a wake or `deadline` on the world's clock
        /// (`futex(FUTEX_WAIT)` on a shared word), and returns how the wait ended; `None` at the
        /// deadline.
        ///
        /// # Panics
        /// In a world that refuses the real wait (a simulator that did not override it): its caller
        /// has no error to be told.
        fn futex_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<WaitEnd>;
        /// Wakes up to `n` waiters on `word`; returns how many were woken.
        fn futex_wake(&self, word: &AtomicU32, n: u32) -> u32;
        /// Spins until `*word != expected` and returns the new value; `None` once the world's clock
        /// reaches `deadline`. A simulator that schedules threads yields to the writer instead.
        ///
        /// # Panics
        /// As [`Os::futex_wait_by`].
        fn spin_wait_by(&self, word: &AtomicU32, expected: u32, deadline: Timestamp) -> Option<u32>;
        /// Spins as [`Os::spin_wait_by`] does, on a 64-bit word.
        ///
        /// # Panics
        /// As [`Os::futex_wait_by`].
        fn spin_wait64_by(&self, word: &AtomicU64, expected: u64, deadline: Timestamp) -> Option<u64>;
        /// Evaluates `done` whenever a watched word changes, and once more at `deadline`, and
        /// returns the first `Some` it answers; `None` only when that last evaluation is `None`.
        ///
        /// `done` must not read the clock: in a simulated world a clock advance changes no watched
        /// word, so the deadline is this call's own argument.
        ///
        /// # Panics
        /// As [`Os::futex_wait_by`].
        fn spin_until_by<T>(&self, watch: &[Watched<'_>], deadline: Timestamp, done: impl FnMut() -> Option<T>) -> Option<T>;

        fallible! {
            /// Waits as [`Os::futex_wait_by`] does, as a waiter of the bits `mask`
            /// (`futex(FUTEX_WAIT_BITSET)`): a wake ends the wait only when its mask shares a bit
            /// with `mask`. A plain [`Os::futex_wake`] wakes every waiter, masked or not, and a
            /// waiter of [`Os::futex_wait_by`] is woken by any mask: the kernel gives it all 32 bits.
            ///
            /// One word then carries several conditions: a lock whose waiters for reading and for
            /// writing sleep on one word, woken a kind at a time.
            ///
            /// # Errors
            /// `Unsupported` from a world that does not serve masks; a world that does answers
            /// no error, as [`Os::futex_wait_by`].
            fn futex_wait_bitset_by(&self, word: &AtomicU32, expected: u32, mask: NonZeroU32, deadline: Timestamp) -> io::Result<Option<WaitEnd>>;
            /// Wakes up to `n` waiters on `word` whose mask shares a bit with `mask`
            /// (`futex(FUTEX_WAKE_BITSET)`); returns how many were woken.
            ///
            /// # Errors
            /// As [`Os::futex_wait_bitset_by`].
            fn futex_wake_bitset(&self, word: &AtomicU32, n: u32, mask: NonZeroU32) -> io::Result<u32>;

            // ------------------------------------------------------------------ poll

            /// Sets each entry's [`PollEntry::readiness`] and returns how many are ready; `Ok(None)`
            /// when none is (`ppoll(2)` with a zero timeout: it never waits).
            ///
            /// # Errors
            /// `InvalidInput` for an entry asking [`Interest::EDGE`] or [`Interest::ONESHOT`]; as
            /// `ppoll(2)`: `EINVAL` past `RLIMIT_NOFILE` entries.
            fn poll(&self, entries: &mut [PollEntry<'_, Self>]) -> io::Result<Option<NonZeroUsize>>;
            /// Answers as [`Os::poll`] does, after waiting until an entry is ready or the world's
            /// clock reaches `deadline` (`Ok(None)` then).
            ///
            /// # Errors
            /// As [`Os::poll`]; `EINTR` when a signal arrives first.
            fn poll_by(&self, entries: &mut [PollEntry<'_, Self>], deadline: Timestamp) -> io::Result<Option<NonZeroUsize>>;

            // ------------------------------------------------------------------ the poller

            /// Makes a poller (`epoll_create1(2)`): an interest list of descriptors, each with the
            /// caller's [`Token`]. It is itself a descriptor of `Os`, so a poller can be added to
            /// another; in a forked child each call on it answers `Forked`.
            ///
            /// # Errors
            /// As `epoll_create1(2)`: `EMFILE` past `RLIMIT_NOFILE`.
            fn poller_create(&self) -> io::Result<Self::Poller>;
            /// Adds `fd` to poller `p` for `interest`, its events carrying `token`
            /// (`epoll_ctl(EPOLL_CTL_ADD)`).
            ///
            /// # Errors
            /// `Forked` in a forked child; as `epoll_ctl(2)`: `EEXIST` for a descriptor already
            /// added, `EPERM` for one that cannot be polled (a regular file).
            fn poller_add(&self, p: &Self::Poller, fd: &(impl AsDescriptor<Self> + ?Sized), interest: Interest, token: Token) -> io::Result<()>;
            /// Changes the interest and token of `fd` in poller `p` (`epoll_ctl(EPOLL_CTL_MOD)`),
            /// which also re-arms a [`Interest::ONESHOT`] descriptor.
            ///
            /// # Errors
            /// `Forked` in a forked child; as `epoll_ctl(2)`: `ENOENT` for a descriptor not added.
            fn poller_modify(&self, p: &Self::Poller, fd: &(impl AsDescriptor<Self> + ?Sized), interest: Interest, token: Token) -> io::Result<()>;
            /// Removes `fd` from poller `p` (`epoll_ctl(EPOLL_CTL_DEL)`).
            ///
            /// # Errors
            /// `Forked` in a forked child; as `epoll_ctl(2)`: `ENOENT` for a descriptor not added.
            fn poller_delete(&self, p: &Self::Poller, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<()>;
        }

        /// Fills the front of `events` with the descriptors of poller `p` that are ready, and
        /// answers that filled part; `Ok(None)` when none is (`epoll_wait(2)` with a zero timeout:
        /// it never waits). Never an empty slice.
        ///
        /// # Errors
        /// `Forked` in a forked child; `InvalidInput` for an empty `events`; as `epoll_wait(2)`.
        fn poller_wait<'e>(&self, p: &Self::Poller, events: &'e mut [Event]) -> io::Result<Option<&'e [Event]>> {
            let _ = (p, events);
            Err(unsupported())
        }
        /// Answers as [`Os::poller_wait`] does, after waiting until a descriptor is ready or the
        /// world's clock reaches `deadline` (`Ok(None)` then).
        ///
        /// # Errors
        /// As [`Os::poller_wait`]; `EINTR` when a signal arrives first.
        fn poller_wait_by<'e>(&self, p: &Self::Poller, events: &'e mut [Event], deadline: Timestamp) -> io::Result<Option<&'e [Event]>> {
            let _ = (p, events, deadline);
            Err(unsupported())
        }
    };
}

pub(super) use wait_calls;
