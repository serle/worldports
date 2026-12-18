//! `Os`'s completion driver: the ring's setup, its fixed-file table, its pools and slots.

/// Expands to `Os`'s ring calls.
macro_rules! ring_calls {
    () => {
        // ------------------------------------------------------------------ the completion driver

        fallible! {
            /// Makes a ring of shape `cfg` (`io_uring_setup(2)`), with its slots mapped and
            /// registered, its receive pool given to the kernel, and its fixed-file table made:
            /// `cfg.files` entries for [`Os::ring_register`] and as many for the sockets a ring
            /// `accept` takes. In a forked child every call on it answers `Forked`, and its drop
            /// does nothing.
            ///
            /// # Errors
            /// `InvalidInput` for a shape the kernel cannot hold (no entries, more than 32,768;
            /// more than 16,384 slots and caller entries together; a slot of more than 1 GiB); as `io_uring_setup(2)`,
            /// `mmap(2)` and `io_uring_register(2)`: `ENOMEM` when the slots pass
            /// `RLIMIT_MEMLOCK`, `EMFILE` past `RLIMIT_NOFILE`.
            fn ring_setup(&self, cfg: RingConfig) -> io::Result<Self::Ring<AnyThread>>;
            /// Makes a ring of shape `cfg` as [`Os::ring_setup`] does, entered only by the calling
            /// thread (`IORING_SETUP_SINGLE_ISSUER`), which the kernel lets run the ring's
            /// completion work only when it asks for completions (`IORING_SETUP_DEFER_TASKRUN`),
            /// with 32-byte completions. An `io_uring` zero-copy receive needs such a ring.
            ///
            /// The ring and what it lends are not `Send`: see
            /// [`SingleIssuer`](crate::SingleIssuer), also for what a call made from another
            /// thread all the same answers.
            ///
            /// Its descriptor is readable when a completion is due, though the kernel runs the
            /// completion's work only at the next enter: add it to a poller
            /// ([`Os::poller_add`]) to wait for it beside other descriptors. The first such wait on
            /// the ring's own thread may end with `EINTR`: wait again.
            ///
            /// # Errors
            /// As [`Os::ring_setup`]; `InvalidInput` for a `cfg` with `sq_poll`, which the kernel
            /// refuses beside deferred completion work.
            fn ring_setup_single_issuer(&self, cfg: RingConfig) -> io::Result<Self::Ring<SingleIssuer>>;
            /// Makes a ring of shape `cfg` as [`Os::ring_setup`] does, whose completions are
            /// polled from the device rather than raised by its interrupt
            /// (`IORING_SETUP_IOPOLL`): see [`Polled`](crate::Polled) for what it runs.
            ///
            /// The making succeeds whatever drives the machine has. A drive without poll queues
            /// is refused where its file is registered ([`Os::ring_register`]).
            ///
            /// # Errors
            /// As [`Os::ring_setup`].
            fn ring_setup_polled(&self, cfg: RingConfig) -> io::Result<Self::Ring<Polled>>;
            /// Puts `fd` in an empty entry of `ring`'s fixed-file table, where the ring holds its
            /// own reference to it, and returns the entry's claim. An operation names the entry,
            /// so the program may close `fd` at once.
            ///
            /// # Errors
            /// `ENFILE` when every entry of the ring's range is open or closing; on a
            /// [`Polled`](crate::Polled) ring, `Unsupported` with
            /// [`PolledRefusal::NoPollQueues`](crate::PolledRefusal::NoPollQueues) inside for a
            /// file on no drive with poll queues; `Forked` in a forked child; as
            /// `io_uring_register(2)` and `fstat(2)`.
            fn ring_register<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile<I>>;
            /// Returns the receive pool `ring` was made with.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_recv_group<I: RingIssuer>(&self, ring: &Self::Ring<I>) -> io::Result<Group>;
            /// Maps `slots` more slots as a receive pool of their own and gives them to the
            /// kernel, so one noisy socket's burst cannot empty another's pool.
            ///
            /// # Errors
            /// `InvalidInput` for no slots, or more than the ring can register; `Forked` in a
            /// forked child; as `mmap(2)` and `io_uring_register(2)`.
            fn ring_new_recv_group<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, slots: u32) -> io::Result<Group>;
            /// Lends a slot of `ring`'s send pool, empty; `Ok(None)` when every send slot is out.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_take_slot<I: RingIssuer>(&self, ring: &mut Self::Ring<I>) -> io::Result<Option<Slot<I>>>;
            /// Copies `bytes` to the start of `slot`, up to the slot's length, sets the slot's
            /// length to what was copied, and returns it.
            ///
            /// # Errors
            /// `InvalidInput` for a claim of another ring or a slot not lent at the claim's
            /// generation; `Forked` in a forked child.
            fn ring_fill<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, slot: &mut Slot<I>, bytes: &[u8]) -> io::Result<usize>;
            /// Copies `bytes` into `slot` from offset `at`, up to the slot's end, extends the
            /// slot's length to cover them, and returns how many were copied.
            ///
            /// # Errors
            /// As [`Os::ring_fill`]; `InvalidInput` for `at` past the slot's end.
            fn ring_fill_at<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, slot: &mut Slot<I>, at: usize, bytes: &[u8]) -> io::Result<usize>;
            /// Sets `slot`'s length to `len`: for bytes written through
            /// [`Os::ring_slot_bytes_mut`].
            ///
            /// # Errors
            /// As [`Os::ring_fill`]; `InvalidInput` for `len` past the slot's end.
            fn ring_set_len<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, slot: &mut Slot<I>, len: usize) -> io::Result<()>;
            /// Returns how many operations, lent slots and closing entries `ring` holds, and the
            /// process's dropped claims.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_stats<I: RingIssuer>(&self, ring: &Self::Ring<I>) -> io::Result<RingStats>;
            /// Returns whether the kernel has dropped the pages of the registration `release`
            /// names: whether its tag's completion has been reaped. The answer moves only at a
            /// reap (`ring_next`, a wait), never on its own.
            ///
            /// # Errors
            /// `InvalidInput` for a release of another ring; `Forked` in a forked child.
            fn ring_buffer_released<I: RingIssuer>(&self, ring: &Self::Ring<I>, release: BufferRelease) -> io::Result<bool>;
            /// Moves into `out` the releases whose tags were reaped since the last call, and
            /// returns how many. An entry registered and given back again before a call is
            /// reported only for its latest release, once that one's tag is reaped; asking after the
            /// earlier one ([`Os::ring_buffer_released`]) still answers `true`.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_released_buffers<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, out: &mut Vec<BufferRelease>) -> io::Result<usize>;
            /// Hands the kernel every operation pushed and not yet taken, and returns how many
            /// it took. It never waits: a plain submit always has an answer.
            ///
            /// On a ring with a submission thread (`RingConfig::sq_poll`) the thread takes them
            /// itself, so a submit only wakes it if it sleeps, and answers how many it had not
            /// yet taken: 0 when it has already taken them all.
            ///
            /// # Errors
            /// `Forked` in a forked child; as `io_uring_enter(2)`: `EBUSY` or `EAGAIN` when the
            /// completion queue is full, the pushed operations kept for the next submit.
            fn ring_submit<I: RingIssuer>(&self, ring: &mut Self::Ring<I>) -> io::Result<u32>;
            /// Submits what is pushed, then waits until `wait_for` completions are ready, or
            /// `deadline` on the world's clock: `Ok(Some(n))` with the count submitted, `Ok(None)`
            /// at the deadline. The operations submitted are the kernel's either way.
            ///
            /// # Errors
            /// As [`Os::ring_submit`].
            fn ring_enter_by<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, wait_for: u32, deadline: Timestamp) -> io::Result<Option<u32>>;
            /// Registers the caller's `len` bytes at `addr` in an empty entry of `ring`'s buffer
            /// table (`IORING_REGISTER_BUFFERS_UPDATE`), for fixed reads and writes of its
            /// [`FixedSlice`](crate::FixedSlice)s, and returns the entry's claim. The kernel pins
            /// the pages for writing, whether the operations read or write them, so the range must
            /// be writable; it charges them to `RLIMIT_MEMLOCK` (unless the process has
            /// `CAP_IPC_LOCK`) until it unpins them, after
            /// [`Os::ring_unregister_buffer`] (`RingStats::unpinning`).
            ///
            /// # Safety
            ///
            /// The `len` bytes at `addr` are mapped anonymous or shared-memory pages, and they are
            /// not unmapped, remapped or reused for other memory until
            /// [`Os::ring_unregister_buffer`] answers `Ok` for the claim; a claim never given back
            /// (dropped, or its ring dropped first) leaves them the kernel's for good.
            ///
            /// Between operations the caller reaches the bytes as it likes, references included.
            /// Only a fixed operation pushed and not yet reaped makes the kernel read or write
            /// them, and the promise for that span is made where the operation is made
            /// ([`RingOp::read_fixed`](crate::RingOp::read_fixed),
            /// [`RingOp::write_fixed`](crate::RingOp::write_fixed)).
            ///
            /// # Errors
            /// `ENFILE` when every entry of the ring's caller range (`RingConfig::buffers`) is
            /// registered or still unpinning; `InvalidInput` for an empty range or one of more
            /// than 1 GiB (the kernel's limit for one entry), asked of no kernel; `Forked` in a
            /// forked child; as `io_uring_register(2)`: `ENOMEM` past `RLIMIT_MEMLOCK`, `EFAULT`
            /// for pages it cannot pin for writing (a read-only mapping, a file mapping's).
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn ring_register_buffer<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, addr: NonNull<u8>, len: usize) -> io::Result<BufferIndex>;
            /// Reads Identify page `cns` from the NVMe namespace's character device `fd`
            /// (`/dev/ngXnY`), through the controller: an admin command, read at open.
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not a character device; as `ioctl(2)`:
            /// `ENOTTY` from a device that is not NVMe, and the device's refusal of the command.
            fn nvme_identify(&self, fd: &impl AsDescriptor<Self>, cns: Cns) -> io::Result<IdentifyPage>;
            /// Reads the namespace behind the NVMe character device `fd` (`/dev/ngXnY`): its
            /// device number, its id, its block size and its metadata format, which a ring's
            /// typed NVMe operations are checked against. The answer is the namespace as read
            /// now: a namespace formatted again afterwards (another block size, by an admin
            /// Format) leaves it stale, and an operation checked against it may then name more
            /// bytes than its slot holds. Read it again after any format.
            ///
            /// # Errors
            /// `InvalidInput` for a descriptor that is not a character device, the namespace's
            /// block device included; as `fstat(2)` and `ioctl(2)`: `ENOTTY` from a device that
            /// is not an NVMe namespace.
            fn nvme_namespace(&self, fd: &impl AsDescriptor<Self>) -> io::Result<NvmeNamespace>;
        }

        /// Pushes `op` into `ring`'s submission queue, unsubmitted; a refusal hands it back
        /// whole. A slot the operation carries is the kernel's from here until its final
        /// completion.
        ///
        /// # Errors
        /// `ResourceBusy` when the submission queue is full: submit and push again, as
        /// [`Os::ring_push_or_submit`] does; `ResourceBusy` too while as many operations as the
        /// completion queue holds are in flight or completed and not yet read with
        /// [`Os::ring_next`]; `Unsupported` for an operation the world does not run, with
        /// [`PolledRefusal::Operation`](crate::PolledRefusal::Operation) inside for one a
        /// [`Polled`](crate::Polled) ring cannot;
        /// `InvalidInput` for a foreign or stale claim, a slot
        /// not lent at its claim's generation, an NVMe operation on a ring without
        /// `big_entries`, or one whose namespace is not its fixed file's device or whose length
        /// is not a whole number of blocks, at most 65,536; `Unsupported` for an NVMe read or
        /// write on a namespace formatted with metadata; `Forked` in a forked child.
        fn ring_push<'f, I: RingIssuer>(&self, ring: &mut Self::Ring<I>, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: op })
        }
        /// Pushes `ops` as one linked chain: the kernel runs them in order, and a failure or a
        /// short transfer completes the rest with `ECANCELED`. All or none: every operation is
        /// checked before any is pushed.
        ///
        /// # Errors
        /// As [`Os::ring_push`], for any operation of the chain; `ResourceBusy` when the queue
        /// has fewer free entries than the chain; `InvalidInput` for one slot twice, a
        /// multishot operation, or a chain longer than the queue. The chain is handed back.
        fn ring_push_chain<'f, I: RingIssuer, const N: usize>(&self, ring: &mut Self::Ring<I>, ops: [RingOp<'f, I>; N]) -> Result<(), HandBackError<[RingOp<'f, I>; N]>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: ops })
        }
        /// Pushes `op`, and on `ResourceBusy` submits once and pushes again. On a ring with a
        /// submission thread the submit waits until the thread has freed an entry.
        ///
        /// # Errors
        /// As [`Os::ring_push`] for the second push; the submit's own error, with the operation
        /// handed back, when the submit fails.
        fn ring_push_or_submit<'f, I: RingIssuer>(&self, ring: &mut Self::Ring<I>, op: RingOp<'f, I>) -> Result<(), HandBackError<RingOp<'f, I>>> {
            match self.ring_push(ring, op) {
                Err(refused) if refused.error.kind() == io::ErrorKind::ResourceBusy => match self.ring_submit(ring) {
                    Ok(_) => self.ring_push(ring, refused.value),
                    Err(error) => Err(HandBackError { error, value: refused.value }),
                },
                pushed => pushed,
            }
        }
        /// Returns the next completion, lent until it is dropped; `Ok(None)` when none is posted.
        /// Its drop moves the queue past it and returns its slot.
        ///
        /// # Errors
        /// `Forked` in a forked child, where nothing will ever complete.
        fn ring_next<'r, I: RingIssuer>(&self, ring: &'r mut Self::Ring<I>) -> io::Result<Option<Self::Completion<'r, I>>> {
            let _ = ring;
            Err(unsupported())
        }

        /// Returns every byte of `slot`, borrowed from `ring` until the next ring call.
        ///
        /// # Errors
        /// As [`Os::ring_fill`].
        fn ring_slot_bytes_mut<'r, I: RingIssuer>(&self, ring: &'r mut Self::Ring<I>, slot: &Slot<I>) -> io::Result<&'r mut [u8]> {
            let _ = (ring, slot);
            Err(unsupported())
        }
        /// Gives `file`'s entry up. Once no pushed operation names it the ring empties it and
        /// closes its descriptor: at once when none does, or else when the last one's final
        /// completion is reaped, after the ring has cancelled them (`cancel_fixed_file`) and
        /// submitted. A late operation acts on the file it was pushed for, never another
        /// registered there after.
        ///
        /// # Errors
        /// `InvalidInput` for a claim of another ring, or one already given up; `Forked` in a
        /// forked child. Each hands the claim back.
        fn ring_unregister<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, file: FixedFile<I>) -> Result<(), HandBackError<FixedFile<I>>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: file })
        }
        /// Empties `buffer`'s entry once no fixed operation naming it is pushed and not yet
        /// finally completed: from `Ok` no operation of the ring reads or writes the range, and
        /// the caller may reuse it.
        ///
        /// The pages stay pinned, and charged to `RLIMIT_MEMLOCK`, until the kernel says it has
        /// dropped them, with a completion of the ring's own (the registration's tag) that any
        /// later `ring_next` or wait reaps and never hands out. Until then the answered
        /// [`BufferRelease`] reads as not released ([`Os::ring_buffer_released`]),
        /// [`RingStats::unpinning`](crate::RingStats::unpinning) counts the entry, and its index
        /// is not handed out again.
        ///
        /// # Errors
        /// `ResourceBusy` while a fixed read or write of the entry is out; `InvalidInput` for a
        /// claim of another ring or one already given back; `Forked` in a forked child; as
        /// `io_uring_register(2)`. Each hands the claim back.
        fn ring_unregister_buffer<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, buffer: BufferIndex) -> Result<BufferRelease, HandBackError<BufferIndex>> {
            let _ = ring;
            Err(HandBackError {
                error: unsupported(),
                value: buffer,
            })
        }
        /// Closes `ring` without waiting: cancels what is in flight, and hands the ring back, to
        /// be closed again, while any of it has not ended. Completions not read are dropped, as
        /// the ring's own drop drops them, so read what matters first.
        ///
        /// A ring closed so never waits in its drop, which is the fallback: it waits up to
        /// [`RingConfig::drop_within`](crate::RingConfig::drop_within).
        ///
        /// # Errors
        /// `ResourceBusy` while an operation is in flight; `Forked` in a forked child; on a
        /// single-issuer ring, `PermissionDenied` from another thread; as [`Os::ring_submit`].
        /// Each hands the ring back.
        fn ring_close<I: RingIssuer>(&self, ring: Self::Ring<I>) -> Result<(), HandBackError<Self::Ring<I>>> {
            Err(HandBackError { error: unsupported(), value: ring })
        }
        /// Closes `ring` as [`Os::ring_close`] does, waiting for its operations to end until
        /// `deadline` on the world's clock.
        ///
        /// # Errors
        /// As [`Os::ring_close`], with `ResourceBusy` for a ring still in use at the deadline.
        fn ring_close_by<I: RingIssuer>(&self, ring: Self::Ring<I>, deadline: Timestamp) -> Result<(), HandBackError<Self::Ring<I>>> {
            let _ = deadline;
            Err(HandBackError { error: unsupported(), value: ring })
        }
        /// Returns `slot` to its ring's pools: the receive pool it last left if that pool is
        /// short, else the setup's receive pool if that one is, else the send pool.
        ///
        /// # Errors
        /// As [`Os::ring_fill`], handing the claim back.
        fn ring_give_back<I: RingIssuer>(&self, ring: &mut Self::Ring<I>, slot: Slot<I>) -> Result<(), HandBackError<Slot<I>>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: slot })
        }
    };
}

pub(super) use ring_calls;
