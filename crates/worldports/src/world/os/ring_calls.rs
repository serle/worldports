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
            /// more than 16,384 slots; a slot of more than 1 GiB); as `io_uring_setup(2)`,
            /// `mmap(2)` and `io_uring_register(2)`: `ENOMEM` when the slots pass
            /// `RLIMIT_MEMLOCK`, `EMFILE` past `RLIMIT_NOFILE`.
            fn ring_setup(&self, cfg: RingConfig) -> io::Result<Self::Ring>;
            /// Puts `fd` in an empty entry of `ring`'s fixed-file table, where the ring holds its
            /// own reference to it, and returns the entry's claim. An operation names the entry,
            /// so the program may close `fd` at once.
            ///
            /// # Errors
            /// `ENFILE` when every entry of the ring's range is open or closing; `Forked` in a
            /// forked child; as `io_uring_register(2)` and `fstat(2)`.
            fn ring_register(&self, ring: &mut Self::Ring, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<FixedFile>;
            /// Returns the receive pool `ring` was made with.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_recv_group(&self, ring: &Self::Ring) -> io::Result<Group>;
            /// Maps `slots` more slots as a receive pool of their own and gives them to the
            /// kernel, so one noisy socket's burst cannot empty another's pool.
            ///
            /// # Errors
            /// `InvalidInput` for no slots, or more than the ring can register; `Forked` in a
            /// forked child; as `mmap(2)` and `io_uring_register(2)`.
            fn ring_new_recv_group(&self, ring: &mut Self::Ring, slots: u32) -> io::Result<Group>;
            /// Lends a slot of `ring`'s send pool, empty; `Ok(None)` when every send slot is out.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_take_slot(&self, ring: &mut Self::Ring) -> io::Result<Option<Slot>>;
            /// Copies `bytes` to the start of `slot`, up to the slot's length, sets the slot's
            /// length to what was copied, and returns it.
            ///
            /// # Errors
            /// `InvalidInput` for a claim of another ring or a slot not lent at the claim's
            /// generation; `Forked` in a forked child.
            fn ring_fill(&self, ring: &mut Self::Ring, slot: &mut Slot, bytes: &[u8]) -> io::Result<usize>;
            /// Copies `bytes` into `slot` from offset `at`, up to the slot's end, extends the
            /// slot's length to cover them, and returns how many were copied.
            ///
            /// # Errors
            /// As [`Os::ring_fill`]; `InvalidInput` for `at` past the slot's end.
            fn ring_fill_at(&self, ring: &mut Self::Ring, slot: &mut Slot, at: usize, bytes: &[u8]) -> io::Result<usize>;
            /// Sets `slot`'s length to `len`: for bytes written through
            /// [`Os::ring_slot_bytes_mut`].
            ///
            /// # Errors
            /// As [`Os::ring_fill`]; `InvalidInput` for `len` past the slot's end.
            fn ring_set_len(&self, ring: &mut Self::Ring, slot: &mut Slot, len: usize) -> io::Result<()>;
            /// Returns how many operations, lent slots and closing entries `ring` holds, and the
            /// process's dropped claims.
            ///
            /// # Errors
            /// `Forked` in a forked child.
            fn ring_stats(&self, ring: &Self::Ring) -> io::Result<RingStats>;
            /// Hands the kernel every operation pushed and not yet taken, and returns how many
            /// it took. It never waits: a plain submit always has an answer.
            ///
            /// # Errors
            /// `Forked` in a forked child; as `io_uring_enter(2)`: `EBUSY` or `EAGAIN` when the
            /// completion queue is full, the pushed operations kept for the next submit.
            fn ring_submit(&self, ring: &mut Self::Ring) -> io::Result<u32>;
            /// Submits what is pushed, then waits until `wait_for` completions are ready, or
            /// `deadline` on the world's clock: `Ok(Some(n))` with the count submitted, `Ok(None)`
            /// at the deadline. The operations submitted are the kernel's either way.
            ///
            /// # Errors
            /// As [`Os::ring_submit`].
            fn ring_enter_by(&self, ring: &mut Self::Ring, wait_for: u32, deadline: Timestamp) -> io::Result<Option<u32>>;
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
        /// [`Os::ring_next`]; `Unsupported` for an operation the world does not run;
        /// `InvalidInput` for a foreign or stale claim, a slot
        /// not lent at its claim's generation, an NVMe operation on a ring without
        /// `big_entries`, or one whose namespace is not its fixed file's device or whose length
        /// is not a whole number of blocks, at most 65,536; `Unsupported` for an NVMe read or
        /// write on a namespace formatted with metadata; `Forked` in a forked child.
        fn ring_push<'f>(&self, ring: &mut Self::Ring, op: RingOp<'f>) -> Result<(), HandBackError<RingOp<'f>>> {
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
        fn ring_push_chain<'f, const N: usize>(&self, ring: &mut Self::Ring, ops: [RingOp<'f>; N]) -> Result<(), HandBackError<[RingOp<'f>; N]>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: ops })
        }
        /// Pushes `op`, and on `ResourceBusy` submits once and pushes again.
        ///
        /// # Errors
        /// As [`Os::ring_push`] for the second push; the submit's own error, with the operation
        /// handed back, when the submit fails.
        fn ring_push_or_submit<'f>(&self, ring: &mut Self::Ring, op: RingOp<'f>) -> Result<(), HandBackError<RingOp<'f>>> {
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
        fn ring_next<'r>(&self, ring: &'r mut Self::Ring) -> io::Result<Option<Self::Completion<'r>>> {
            let _ = ring;
            Err(unsupported())
        }

        /// Returns every byte of `slot`, borrowed from `ring` until the next ring call.
        ///
        /// # Errors
        /// As [`Os::ring_fill`].
        fn ring_slot_bytes_mut<'r>(&self, ring: &'r mut Self::Ring, slot: &Slot) -> io::Result<&'r mut [u8]> {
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
        fn ring_unregister(&self, ring: &mut Self::Ring, file: FixedFile) -> Result<(), HandBackError<FixedFile>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: file })
        }
        /// Returns `slot` to its ring's pools: the receive pool it last left if that pool is
        /// short, else the setup's receive pool if that one is, else the send pool.
        ///
        /// # Errors
        /// As [`Os::ring_fill`], handing the claim back.
        fn ring_give_back(&self, ring: &mut Self::Ring, slot: Slot) -> Result<(), HandBackError<Slot>> {
            let _ = ring;
            Err(HandBackError { error: unsupported(), value: slot })
        }
    };
}

pub(super) use ring_calls;
