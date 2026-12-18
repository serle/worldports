//! `Os`'s calls on descriptors, the eventfd among them.

/// Expands to `Os`'s calls on descriptors.
macro_rules! descriptor_calls {
    () => {
        /// Takes in a descriptor made outside the world (one a device library exported, one the
        /// caller opened) as one of the world's own: from here on it is named in calls like
        /// any other and closed by the world when dropped. Until this call a library's
        /// descriptor is the library's, or the caller's `OwnedFd`: the world knows nothing
        /// of it.
        ///
        /// A world over the kernel makes it non-blocking (`O_NONBLOCK` on the description,
        /// which every holder of the description shares: adopt only one the program alone
        /// holds) and learns its kind once. A simulated world has no real descriptor of
        /// its own to stand beside this one: it either keeps the real one as an opaque
        /// resource it counts and closes at its end, or refuses. Either way an observer
        /// sees the call.
        ///
        /// The adopted descriptor follows the world's fork rule as one it made does. The
        /// call does not change its close-on-exec flag: `fcntl_getfd` reads it.
        ///
        /// # Errors
        /// Each hands `fd` back, still open: `Unsupported` from a world that does not
        /// adopt; an observer's refusal.
        fn adopt_fd(&self, fd: OwnedFd) -> Result<Self::Fd, HandBackError<OwnedFd>> {
            Err(HandBackError { error: unsupported(), value: fd })
        }
        /// Takes descriptor number `number` in as one of the world's own, as
        /// [`Os::adopt_fd`] does an `OwnedFd`: the way back for a number the program gave up and
        /// found still its own, with [`Os::kcmp_file_number`].
        ///
        /// # Safety
        ///
        /// `number` is open and the caller's alone to close: no other value owns it, and nothing
        /// else in the process may close it or make a descriptor at it while the call runs. A
        /// number given up to a library is the caller's again only once it knows the library
        /// kept no hold on it (its import failed) and `kcmp_file_number` against a duplicate
        /// the caller holds answered `Equal`, with no other code able to have opened the same
        /// file at that number since.
        ///
        /// # Errors
        /// As [`Os::adopt_fd`]: each hands the number back, as an `OwnedFd`, still open.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn adopt_fd_number(&self, number: RawFd) -> Result<Self::Fd, HandBackError<OwnedFd>> {
            // SAFETY: `number` is open and the caller's alone (this fn's contract).
            let value = unsafe { OwnedFd::from_raw_fd(number) };
            Err(HandBackError { error: unsupported(), value })
        }
        /// Duplicates `fd` to the lowest free number at or above `floor`, close-on-exec
        /// (`fcntl(2)` `F_DUPFD_CLOEXEC`), and hands the duplicate out of the world.
        ///
        /// For a library that may close the number it is given even when it fails: a number far
        /// above the ones the program's threads reuse is never one another thread has opened
        /// since. [`Os::getrlimit`] of [`RlimitResource::Nofile`](crate::RlimitResource::Nofile)
        /// says how high a floor may go.
        ///
        /// # Errors
        /// As `fcntl(2)`: `EINVAL` for a floor below 0 or at or past the soft `RLIMIT_NOFILE`,
        /// `EMFILE` when no number from `floor` up is free; `Unsupported` in a world whose
        /// descriptors are no real ones.
        fn dup_cloexec_from(&self, fd: &impl AsDescriptor<Self>, floor: RawFd) -> io::Result<OwnedFd> {
            let _ = (fd, floor);
            Err(unsupported())
        }
        fallible! {
            // ------------------------------------------------------------------ descriptors

            /// Duplicates `fd` (`dup(2)`).
            ///
            /// # Errors
            /// As `dup(2)`.
            fn dup(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Self::Fd>;
            /// Duplicates `fd`, close-on-exec (`fcntl(2)` `F_DUPFD_CLOEXEC`).
            ///
            /// # Errors
            /// As `fcntl(2)`.
            fn dup_cloexec(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Self::Fd>;
            /// Returns `fd`'s status flags and access mode (`fcntl(2)` `F_GETFL`).
            ///
            /// # Errors
            /// As `fcntl(2)`.
            fn fcntl_getfl(&self, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<StatusFlags>;
            /// Turns one status flag of `fd` on or off, leaving the others as they are (`fcntl(2)`
            /// `F_GETFL`, then `F_SETFL`): a library's blocking channel made non-blocking, say.
            ///
            /// A description whose calls pass the kernel no per-call no-wait flag stays
            /// non-blocking, through whichever handle names it (the world's own, a borrowed view, a
            /// duplicate, one received over a socket): a listening socket (an accept) and an
            /// eventfd (its write), which on a blocking descriptor would wait. A description
            /// shared with another process is out of the world's reach: that process may change
            /// its flags.
            ///
            /// # Errors
            /// `InvalidInput` for turning [`StatusFlag::NonBlock`] off on such a description; else
            /// as `fcntl(2)`.
            fn fcntl_setfl(&self, fd: &(impl AsDescriptor<Self> + ?Sized), flag: StatusFlag, on: bool) -> io::Result<()>;
            /// Returns `fd`'s descriptor flags, `FD_CLOEXEC` (`fcntl(2)` `F_GETFD`).
            ///
            /// # Errors
            /// As `fcntl(2)`.
            fn fcntl_getfd(&self, fd: &impl AsDescriptor<Self>) -> io::Result<i32>;
            /// Compares two descriptors of this process (`kcmp(2)` `KCMP_FILE`): `Equal` when they
            /// share one open file description.
            ///
            /// # Errors
            /// As `kcmp(2)`.
            fn kcmp_file(&self, a: &impl AsDescriptor<Self>, b: &impl AsDescriptor<Self>) -> io::Result<Ordering>;
            /// Compares the open file description behind `held` with descriptor number `number`
            /// (`kcmp(2)` `KCMP_FILE`): `Equal` when the number still names `held`'s file. For a
            /// number the program gave up to a library that may or may not have closed it: keep a
            /// duplicate as `held`, and after the library's failure this says whether the number
            /// is still that file (close or adopt it) or was closed (and may name another file
            /// now). The call only looks the number up; it neither uses nor closes it.
            ///
            /// # Errors
            /// As `kcmp(2)`: `EBADF` when nothing is open at `number`.
            fn kcmp_file_number(&self, held: &impl AsDescriptor<Self>, number: RawFd) -> io::Result<Ordering>;

            // ------------------------------------------------------------------ the eventfd

            /// Creates an eventfd counting from `initial` (`eventfd(2)`), always non-blocking and
            /// close-on-exec, so neither direction ever waits; [`Os::fcntl_setfl`] refuses to make
            /// it blocking.
            ///
            /// # Errors
            /// As `eventfd(2)`: `EMFILE` past `RLIMIT_NOFILE`.
            fn eventfd(&self, initial: u32, flags: EventfdFlags) -> io::Result<Self::Fd>;
            /// Takes the count (one, with [`EventfdFlags::SEMAPHORE`]); `Ok(None)` while it is zero.
            ///
            /// # Errors
            /// As `read(2)` of an eventfd.
            fn eventfd_read(&self, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<Option<NonZeroU64>>;
            /// Takes the count as [`Os::eventfd_read`] does, waiting for one until `deadline` on the
            /// world's clock (`Ok(None)` then).
            ///
            /// # Errors
            /// As [`Os::eventfd_read`], and `ppoll(2)`'s.
            fn eventfd_read_by(&self, fd: &(impl AsDescriptor<Self> + ?Sized), deadline: Timestamp) -> io::Result<Option<NonZeroU64>>;
            /// Adds `n` to the count; `Ok(None)` when that would carry it past its maximum,
            /// `u64::MAX - 1`, until a reader makes room.
            ///
            /// The write passes the kernel no per-call no-wait flag: on an eventfd made outside
            /// the world and left blocking, it waits while the count is within `n` of its maximum.
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not an eventfd, and for `n == u64::MAX`, as
            /// the kernel refuses it; else as `write(2)`.
            fn eventfd_write(&self, fd: &(impl AsDescriptor<Self> + ?Sized), n: u64) -> io::Result<Option<()>>;
            /// Adds `n` as [`Os::eventfd_write`] does, waiting for room until `deadline` on the
            /// world's clock (`Ok(None)` then).
            ///
            /// # Errors
            /// As [`Os::eventfd_write`], and `ppoll(2)`'s.
            fn eventfd_write_by(&self, fd: &(impl AsDescriptor<Self> + ?Sized), n: u64, deadline: Timestamp) -> io::Result<Option<()>>;
        }
    };
}

pub(super) use descriptor_calls;
