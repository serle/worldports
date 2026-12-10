//! `Os`'s waits on words, and `poll`.

/// Expands to `Os`'s waits on words and `poll`.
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
        }
    };
}

pub(super) use wait_calls;
