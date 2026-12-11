//! `Os`'s calls on descriptors, the eventfd among them.

/// Expands to `Os`'s calls on descriptors.
macro_rules! descriptor_calls {
    () => {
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
