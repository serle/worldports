//! `Os`'s calls on the wall clock, processes, identity, limits and scheduling.

/// Expands to `Os`'s calls on the wall clock, processes, identity, limits and scheduling.
macro_rules! process_calls {
    () => {
        // ------------------------------------------------------------------ the wall clock

        /// Returns the wall clock `clock` reads (`clock_gettime(2)`): the calendar time, stepped by an
        /// operator or by NTP. It is never a deadline; `w.clock().now()` is the deadline clock.
        fn clock_gettime(&self, clock: WallClockId) -> WallTime;

        // ------------------------------------------------------------------ processes

        /// Returns the caller's PID in its namespace (`getpid(2)`; the PID map's, in a test world).
        fn getpid(&self) -> Pid;
        /// Returns the parent's PID (`getppid(2)`).
        fn getppid(&self) -> Pid;
        /// Returns the calling thread's ID (`gettid(2)`).
        fn gettid(&self) -> Tid;
        /// Returns the caller's process group (`getpgrp(2)`).
        fn getpgrp(&self) -> Pgid;
        fallible! {
            /// Opens a pidfd of process `pid` (`pidfd_open(2)`).
            ///
            /// # Errors
            /// As `pidfd_open(2)`: `ESRCH` for a process that is gone.
            fn pidfd_open(&self, pid: Pid) -> io::Result<Self::Pidfd>;
            /// Opens a pidfd of the process at the other end of the Unix socket `socket`, as the
            /// kernel recorded it when the connection was made (`SO_PEERPIDFD`).
            ///
            /// For a pair made with `socketpair(2)` that is the process that made the pair, at
            /// both ends: a pair made before a `fork` names the parent to the child and to the
            /// parent alike. A handshake that must know its peer exchanges pidfds over the socket
            /// instead, and checks this answer is not its own identity.
            ///
            /// The pidfd may name a process that has exited, and been reaped: the kernel records
            /// the peer at connect and hands its pidfd out after, and the pidfd's identity stays
            /// the peer's. A caller that must know the peer is alive polls the pidfd (readable
            /// once the process has exited).
            ///
            /// # Errors
            /// As `getsockopt(2)`: `ENOTSOCK` for a descriptor that is not a socket, `ENODATA` for
            /// a socket with no peer recorded.
            fn peer_pidfd(&self, socket: &impl AsDescriptor<Self>) -> io::Result<Self::Pidfd>;
            /// Returns the identity of the process `pidfd` names: its pidfs inode (`statx(2)` of
            /// the pidfd), which no other process gets while the system runs.
            ///
            /// # Errors
            /// As `statx(2)`.
            fn process_identity(&self, pidfd: &Self::Pidfd) -> io::Result<ProcessIdentity>;
            /// Returns this process's identity: [`Os::process_identity`] of a pidfd of itself,
            /// read at each call, so a forked child answers its own.
            ///
            /// # Errors
            /// As `pidfd_open(2)` and `statx(2)`.
            fn self_identity(&self) -> io::Result<ProcessIdentity>;
            /// Returns the process's pinned and locked memory and its `RLIMIT_MEMLOCK`
            /// (`/proc/self/status` `VmPin` and `VmLck`, and `getrlimit(2)`).
            ///
            /// # Errors
            /// As `open(2)` and `read(2)` of `/proc/self/status`; `InvalidData` for a report
            /// without the two lines.
            fn memory_pins(&self) -> io::Result<Pins>;
            /// Returns `pid`'s process group (`getpgid(2)`).
            ///
            /// # Errors
            /// As `getpgid(2)`: `ESRCH` for a process that is gone.
            fn getpgid(&self, pid: Pid) -> io::Result<Pgid>;
            /// Moves `pid` into the group `pgid` (`setpgid(2)`); `Pgid::led_by(pid)` makes it lead a
            /// group of its own.
            ///
            /// # Errors
            /// As `setpgid(2)`: `EPERM` across sessions, `EACCES` for a child that has exec'd.
            fn setpgid(&self, pid: Pid, pgid: Pgid) -> io::Result<()>;
            /// Returns whether process `pid` exists (`kill(2)` with signal 0): `ESRCH` answers
            /// `false`, and `EPERM`, a process this one may not signal, `true`.
            ///
            /// # Errors
            /// As `kill(2)`, but for those two.
            fn process_exists(&self, pid: Pid) -> io::Result<bool>;
            /// Sets the signal the calling thread's process gets when the thread that created it
            /// ends (`prctl(2)` `PR_SET_PDEATHSIG`); `None` clears it.
            ///
            /// # Errors
            /// As `prctl(2)`: `EINVAL` for a signal number out of range.
            fn prctl_set_pdeathsig(&self, signal: Option<Signal>) -> io::Result<()>;
            /// Names the calling thread (`prctl(2)` `PR_SET_NAME`), as `/proc/self/task/<tid>/comm`
            /// reads it.
            ///
            /// # Errors
            /// `InvalidInput` for a name over 15 bytes, which the kernel would cut short silently.
            fn prctl_set_name(&self, name: &CStr) -> io::Result<()>;
            /// Lets KSM merge all of the process's anonymous memory, or stops it (`prctl(2)`
            /// `PR_SET_MEMORY_MERGE`).
            ///
            /// # Errors
            /// As `prctl(2)`.
            fn prctl_set_memory_merge(&self, on: bool) -> io::Result<()>;
            /// Returns whether KSM may merge the process's anonymous memory (`prctl(2)`
            /// `PR_GET_MEMORY_MERGE`).
            ///
            /// # Errors
            /// As `prctl(2)`.
            fn prctl_get_memory_merge(&self) -> io::Result<bool>;
            /// Disables transparent huge pages for the process, or enables them (`prctl(2)`
            /// `PR_SET_THP_DISABLE`).
            ///
            /// # Errors
            /// As `prctl(2)`.
            fn prctl_set_thp_disable(&self, on: bool) -> io::Result<()>;
            /// Returns whether transparent huge pages are disabled for the process (`prctl(2)`
            /// `PR_GET_THP_DISABLE`).
            ///
            /// # Errors
            /// As `prctl(2)`.
            fn prctl_get_thp_disable(&self) -> io::Result<bool>;
            /// Returns the calling thread's stack bounds (`pthread_getattr_np(3)`).
            ///
            /// # Errors
            /// As `pthread_getattr_np(3)`.
            fn pthread_getattr_np(&self) -> io::Result<ThreadStack>;
        }
        /// Returns the calling thread's handle (`pthread_self(3)`).
        fn pthread_self(&self) -> Pthread;
        /// Starts a helper that runs `body(arg)` on `stack` sharing the caller's memory (`clone(2)` with
        /// `CLONE_VM`, and what `flags` add: [`CloneVm::VFORK`] suspends the calling thread until the
        /// helper exits). The helper is no participant: it is waited for once, by
        /// [`Os::waitpid_wall`], and with no exit signal (the default) no other wait sees it.
        ///
        /// # Safety
        ///
        /// - `stack` is a writable mapping that nothing else uses (no other helper, no Rust reference
        ///   into it) and that stays mapped until `waitpid_wall` has returned for this helper; the
        ///   helper's stack grows down from its end.
        /// - `body` is sound to run on `arg` while sharing the caller's memory and its thread pointer
        ///   (no `CLONE_SETTLS`): it touches no thread-local (`errno` is the calling thread's while
        ///   that thread is suspended under `VFORK`), takes no lock, allocates nothing, never unwinds,
        ///   and reaches only memory the caller arranged for it through `arg`.
        /// - Without `VFORK` the caller runs on concurrently: memory both touch is accessed atomically
        ///   or by one side at a time, as between two threads.
        ///
        /// # Errors
        /// As `clone(2)`: `EAGAIN` past `RLIMIT_NPROC`, `ENOMEM`.
        #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
        unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, arg: *mut c_void, stack: &Self::Mapping, flags: CloneVm) -> io::Result<Pid> {
            let _ = (body, arg, stack, flags);
            Err(unsupported())
        }
        fallible! {
            /// Reaps the helper `pid` if it has ended, and returns how; `Ok(None)` while it runs
            /// (`wait4(2)` with `__WALL | WNOHANG`).
            ///
            /// A `VFORK` parent resumes before its helper's end is reapable, so a look made at once
            /// often finds it running; a caller that must reap it uses [`Os::waitpid_wall_by`].
            ///
            /// # Errors
            /// As `wait4(2)`: `ECHILD` when the helper was reaped already (by a `__WALL` wait elsewhere).
            fn waitpid_wall(&self, pid: Pid) -> io::Result<Option<ExitStatus>>;
            /// Reaps the helper `pid` as [`Os::waitpid_wall`] does, waiting for its end until
            /// `deadline` on the world's clock (`Ok(None)` then).
            ///
            /// # Errors
            /// As [`Os::waitpid_wall`]; as `pidfd_open(2)` and `ppoll(2)`.
            fn waitpid_wall_by(&self, pid: Pid, deadline: Timestamp) -> io::Result<Option<ExitStatus>>;

            // ------------------------------------------------------------------ identity and limits

            /// Returns the kernel's identity (`uname(2)`).
            ///
            /// # Errors
            /// As `uname(2)`.
            fn uname(&self) -> io::Result<Uname>;
            /// Returns `resource`'s limits (`getrlimit(2)`).
            ///
            /// # Errors
            /// As `getrlimit(2)`.
            fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit>;
            /// Sets `resource`'s limits (`setrlimit(2)`).
            ///
            /// # Errors
            /// As `setrlimit(2)`: `EPERM` raising the hard limit without `CAP_SYS_RESOURCE`.
            fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()>;
        }
        /// Returns the effective user id (`geteuid(2)`).
        fn geteuid(&self) -> u32;
        /// Returns the real user id (`getuid(2)`).
        fn getuid(&self) -> u32;
        fallible! {
            /// Returns the calling thread's effective capabilities (`capget(2)`).
            ///
            /// # Errors
            /// As `capget(2)`.
            fn capget(&self) -> io::Result<CapSet>;

            // ------------------------------------------------------------------ scheduling

            /// Sets the CPUs `pid` may run on (`sched_setaffinity(2)`; `None`: the calling thread).
            ///
            /// # Errors
            /// As `sched_setaffinity(2)`: `EINVAL` when no CPU of `set` is online and allowed.
            fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()>;
            /// Returns the CPUs `pid` may run on (`sched_getaffinity(2)`; `None`: the calling thread).
            ///
            /// # Errors
            /// As `sched_getaffinity(2)`.
            fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet>;
            /// Sets `pid`'s scheduling policy and priority (`sched_setscheduler(2)`; `None`: the calling
            /// thread).
            ///
            /// # Errors
            /// As `sched_setscheduler(2)`: `EPERM` for a real-time policy without `CAP_SYS_NICE` past
            /// `RLIMIT_RTPRIO`.
            fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()>;
            /// Returns `pid`'s scheduling policy (`sched_getscheduler(2)`; `None`: the calling thread).
            ///
            /// # Errors
            /// As `sched_getscheduler(2)`.
            fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy>;
            /// Returns the CPU the calling thread runs on (`sched_getcpu(3)`).
            ///
            /// # Errors
            /// As `getcpu(2)`.
            fn sched_getcpu(&self) -> io::Result<u32>;
            /// Sets `pid`'s nice value (`setpriority(2)`; `None`: the calling thread).
            ///
            /// # Errors
            /// As `setpriority(2)`: `EACCES` lowering it past `RLIMIT_NICE` without `CAP_SYS_NICE`.
            fn setpriority(&self, pid: Option<Pid>, nice: i32) -> io::Result<()>;

            // ------------------------------------------------------------------ machine facts

            /// Returns the process's file-mode creation mask, without changing it (the `Umask:`
            /// line of `/proc/self/status`; `umask(2)` would set it).
            ///
            /// # Errors
            /// As the read of `/proc/self/status`.
            fn umask(&self) -> io::Result<u32>;
        }
        /// Returns the size of a base page (`getauxval(3)` `AT_PAGESZ`).
        fn page_size(&self) -> NonZeroUsize;
        /// Returns the processor's features a program may use: those it has and the kernel
        /// enabled, as std's detection answers them.
        fn cpu_features(&self) -> CpuFeatures;
        /// Reports a resource `what` that its owner could not release and leaves behind: an object
        /// of a library or a device that the world did not make, dropped in a forked child or out
        /// of order. A resource of the world's own is reported by [`Leak::leak`] instead.
        ///
        /// It records and never fails, so a `Drop` may call it, on an unwinding thread too. A test
        /// world keeps each report, with the place of the call, and fails a test that did not
        /// expect one. The default records nothing.
        ///
        /// `what` is the resource's type (`"ibv_pd"`), by which a test names the leaks it expects;
        /// `why` says which one it was and what stopped its release, and is formatted only by a
        /// world that keeps it.
        ///
        /// ```
        /// use worldports::{Os, World};
        ///
        /// /// A protection domain counted by the blocks registered in it.
        /// struct Domain<W: World> {
        ///     world: W,
        ///     blocks: u32,
        /// }
        ///
        /// impl<W: World> Drop for Domain<W> {
        ///     fn drop(&mut self) {
        ///         if self.blocks > 0 {
        ///             let why = format_args!("dropped with {} blocks registered", self.blocks);
        ///             self.world.os().report_leak("ibv_pd", why);
        ///         }
        ///     }
        /// }
        /// ```
        fn report_leak(&self, what: &'static str, why: fmt::Arguments<'_>) {
            let _ = (what, why);
        }
    };
}

pub(super) use process_calls;
