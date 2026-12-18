//! `Kernel`'s rows for memory objects, descriptors, processes, identity, limits, scheduling and randomness.

/// Expands to `Kernel`'s rows for memory objects, descriptors, processes, identity, limits, scheduling and randomness.
macro_rules! process_rows {
    () => {
        /// `memfd_create(2)`.
        #[inline]
        #[track_caller]
        fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<OwnedFd> {
            admit!(self, MemfdCreate);
            raw::memfd_create(name, flags.bits())
        }
        /// `memfd_secret(2)`, close-on-exec.
        #[inline]
        #[track_caller]
        fn memfd_secret(&self) -> io::Result<OwnedFd> {
            admit!(self, MemfdSecret);
            raw::memfd_secret()
        }
        /// `ftruncate(2)`.
        #[inline]
        #[track_caller]
        fn ftruncate(&self, fd: BorrowedFd<'_>, len: u64) -> io::Result<()> {
            admit!(self, Ftruncate);
            raw::ftruncate(fd, len)
        }
        /// `fcntl(2)` with an integer command: the flags and the seals.
        #[inline]
        #[track_caller]
        fn fcntl(&self, fd: BorrowedFd<'_>, command: Fcntl) -> io::Result<i32> {
            admit!(self, Fcntl);
            raw::fcntl(fd, command)
        }
        /// `dup(2)`.
        #[inline]
        #[track_caller]
        fn dup(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
            admit!(self, Dup);
            raw::dup(fd)
        }
        /// `fcntl(2)` `F_DUPFD_CLOEXEC`.
        #[inline]
        #[track_caller]
        fn dup_cloexec(&self, fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
            admit!(self, DupCloexec);
            raw::dup_cloexec(fd)
        }
        /// `fcntl(2)` `F_DUPFD_CLOEXEC` to the lowest free number at or above `floor`.
        #[inline]
        #[track_caller]
        fn dup_cloexec_from(&self, fd: BorrowedFd<'_>, floor: RawFd) -> io::Result<OwnedFd> {
            admit!(self, DupCloexecFrom);
            raw::dup_cloexec_from(fd, floor)
        }
        /// `kcmp(2)` `KCMP_FILE` of two descriptors of this process.
        #[inline]
        #[track_caller]
        fn kcmp_file(&self, a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<Ordering> {
            admit!(self, KcmpFile);
            raw::kcmp_file(a, b)
        }
        /// `kcmp(2)` `KCMP_FILE` of a descriptor of this process and a number it may have closed.
        #[inline]
        #[track_caller]
        fn kcmp_file_number(&self, a: BorrowedFd<'_>, b: RawFd) -> io::Result<Ordering> {
            admit!(self, KcmpFileNumber);
            raw::kcmp_file_number(a, b)
        }
        /// `close(2)`, its answer seen. The descriptor is released whatever it answers.
        #[inline]
        #[track_caller]
        fn close(&self, fd: OwnedFd) -> io::Result<()> {
            admit!(self, Close);
            raw::close(fd)
        }
        /// `eventfd(2)`, non-blocking and close-on-exec.
        #[inline]
        #[track_caller]
        fn eventfd2(&self, initial: u32, flags: EventfdFlags) -> io::Result<OwnedFd> {
            admit!(self, Eventfd2);
            raw::eventfd2(initial, flags)
        }
        /// `read(2)` into `buf`: the bytes read.
        #[inline]
        #[track_caller]
        fn read(&self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<usize> {
            admit!(self, Read);
            raw::read(fd, buf)
        }
        /// `write(2)` of `buf`: the bytes written.
        #[inline]
        #[track_caller]
        fn write(&self, fd: BorrowedFd<'_>, buf: &[u8]) -> io::Result<usize> {
            admit!(self, Write);
            raw::write(fd, buf)
        }
        /// `openat(2)` of `path` under `dir` (`None`: the working directory) with the `O_*` flags
        /// and mode.
        #[inline]
        #[track_caller]
        fn openat(&self, dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int, mode: u32) -> io::Result<OwnedFd> {
            admit!(self, Openat);
            raw_fs::openat(dir, path, flags, mode)
        }
        /// `readlinkat(2)` of `path` under `dir` (`None`: the working directory);
        /// `ENAMETOOLONG` for a target that fills `PATH_MAX`, which `readlink` would cut.
        #[inline]
        #[track_caller]
        fn readlinkat(&self, dir: Option<BorrowedFd<'_>>, path: &Path) -> io::Result<PathBuf> {
            admit!(self, Readlinkat);
            raw_fs::readlinkat(dir, path)
        }

        /// `clock_gettime(2)` of a wall clock, through the vDSO.
        #[inline]
        #[track_caller]
        fn clock_gettime(&self, clock: WallClockId) -> WallTime {
            admit!(@sure self, ClockGettime);
            raw::clock_gettime(clock)
        }
        /// `getpid(2)`.
        #[inline]
        #[track_caller]
        fn getpid(&self) -> Pid {
            admit!(@sure self, Getpid);
            Pid::from_raw(raw::getpid()).unwrap_or(Pid::INIT)
        }
        /// `getppid(2)`.
        #[inline]
        #[track_caller]
        fn getppid(&self) -> Pid {
            admit!(@sure self, Getppid);
            Pid::from_raw(raw::getppid()).unwrap_or(Pid::INIT)
        }
        /// `gettid(2)`.
        #[inline]
        #[track_caller]
        fn gettid(&self) -> Tid {
            admit!(@sure self, Gettid);
            Tid::from_raw(raw::gettid()).expect("invariant: `gettid` answers a positive ID")
        }
        /// `getpgid(2)`.
        #[inline]
        #[track_caller]
        fn getpgid(&self, pid: Pid) -> io::Result<Pgid> {
            admit!(self, Getpgid);
            raw::getpgid(pid)
        }
        /// `getpgrp(2)`.
        #[inline]
        #[track_caller]
        fn getpgrp(&self) -> Pgid {
            admit!(@sure self, Getpgrp);
            Pgid::from_raw(raw::getpgrp()).expect("invariant: `getpgrp` answers a positive ID")
        }
        /// `setpgid(2)`.
        #[inline]
        #[track_caller]
        fn setpgid(&self, pid: Pid, pgid: Pgid) -> io::Result<()> {
            admit!(self, Setpgid);
            raw::setpgid(pid, pgid)
        }
        /// `pidfd_open(2)`.
        #[inline]
        #[track_caller]
        fn pidfd_open(&self, pid: Pid) -> io::Result<OwnedFd> {
            admit!(self, PidfdOpen);
            raw::pidfd_open(pid.as_raw())
        }
        /// `pidfd_open(2)` with `PIDFD_THREAD`: a descriptor of thread `tid` of this process,
        /// readable once the thread has fully exited.
        #[inline]
        #[track_caller]
        fn pidfd_open_thread(&self, tid: Tid) -> io::Result<OwnedFd> {
            admit!(self, PidfdOpenThread);
            raw::pidfd_open_thread(tid.as_raw())
        }
        /// `sched_yield(2)`.
        #[inline]
        #[track_caller]
        fn sched_yield(&self) {
            admit!(@sure self, SchedYield);
            raw::sched_yield();
        }
        /// `kill(2)`.
        #[inline]
        #[track_caller]
        fn kill(&self, pid: Pid, signal: Signal) -> io::Result<()> {
            admit!(self, Kill);
            raw::kill(pid.as_raw(), signal)
        }
        /// `prctl(2)` with an integer option.
        #[inline]
        #[track_caller]
        fn prctl(&self, option: Prctl) -> io::Result<i32> {
            admit!(self, Prctl);
            raw::prctl(option)
        }
        /// `pthread_self(3)`: the C library's handle of the calling thread.
        #[inline]
        #[track_caller]
        fn pthread_self(&self) -> Pthread {
            admit!(@sure self, PthreadSelf);
            raw::pthread_self()
        }
        /// `pthread_getattr_np(3)`: the calling thread's stack.
        #[inline]
        #[track_caller]
        fn pthread_getattr_np(&self) -> io::Result<ThreadStack> {
            admit!(self, PthreadGetattrNp);
            raw::thread_stack()
        }
        /// `clone(2)` with `CLONE_VM` of `body(arg)` on the stack whose top is `top`.
        ///
        /// # Safety
        ///
        /// As `Os::clone_vm`: `top` is the end of a writable run the caller owns and no one else uses
        /// until the helper has been waited for, and `body` is sound to run there on `arg`.
        #[inline]
        #[track_caller]
        unsafe fn clone_vm(&self, body: extern "C" fn(*mut c_void) -> c_int, top: NonNull<u8>, arg: *mut c_void, flags: CloneVm) -> io::Result<Pid> {
            admit!(self, CloneVm);
            // SAFETY: the caller's contract, which is `raw::clone_vm`'s.
            unsafe { raw::clone_vm(body, top.as_ptr(), arg, flags) }
        }
        /// `wait4(2)` with `__WALL | WNOHANG` of a `clone_vm` helper, retried on `EINTR`: `None` while
        /// it runs.
        #[inline]
        #[track_caller]
        fn wait4(&self, pid: Pid) -> io::Result<Option<ExitStatus>> {
            admit!(self, Wait4);
            raw::wait4(pid)
        }

        /// `uname(2)`.
        #[inline]
        #[track_caller]
        fn uname(&self) -> io::Result<Uname> {
            admit!(self, Uname);
            raw::uname()
        }
        /// `getrlimit(2)`.
        #[inline]
        #[track_caller]
        fn getrlimit(&self, resource: RlimitResource) -> io::Result<Rlimit> {
            admit!(self, Getrlimit);
            raw::getrlimit(resource)
        }
        /// `setrlimit(2)`.
        #[inline]
        #[track_caller]
        fn setrlimit(&self, resource: RlimitResource, limit: Rlimit) -> io::Result<()> {
            admit!(self, Setrlimit);
            raw::setrlimit(resource, limit)
        }
        /// `geteuid(2)`.
        #[inline]
        #[track_caller]
        fn geteuid(&self) -> u32 {
            admit!(@sure self, Geteuid);
            raw::geteuid()
        }
        /// `getuid(2)`.
        #[inline]
        #[track_caller]
        fn getuid(&self) -> u32 {
            admit!(@sure self, Getuid);
            raw::getuid()
        }
        /// `capget(2)`: the calling thread's effective set.
        #[inline]
        #[track_caller]
        fn capget(&self) -> io::Result<CapSet> {
            admit!(self, Capget);
            raw::capget()
        }
        /// `sched_setaffinity(2)` of `pid` (`None`: the caller).
        #[inline]
        #[track_caller]
        fn sched_setaffinity(&self, pid: Option<Pid>, set: &CpuSet) -> io::Result<()> {
            admit!(self, SchedSetaffinity);
            raw::sched_setaffinity(pid.map_or(0, Pid::as_raw), set)
        }
        /// `sched_getaffinity(2)` of `pid` (`None`: the caller).
        #[inline]
        #[track_caller]
        fn sched_getaffinity(&self, pid: Option<Pid>) -> io::Result<CpuSet> {
            admit!(self, SchedGetaffinity);
            raw::sched_getaffinity(pid.map_or(0, Pid::as_raw))
        }
        /// `sched_setscheduler(2)` of `pid` (`None`: the caller).
        #[inline]
        #[track_caller]
        fn sched_setscheduler(&self, pid: Option<Pid>, policy: SchedPolicy, priority: i32) -> io::Result<()> {
            admit!(self, SchedSetscheduler);
            raw::sched_setscheduler(pid.map_or(0, Pid::as_raw), policy, priority)
        }
        /// `sched_getscheduler(2)` of `pid` (`None`: the caller).
        #[inline]
        #[track_caller]
        fn sched_getscheduler(&self, pid: Option<Pid>) -> io::Result<SchedPolicy> {
            admit!(self, SchedGetscheduler);
            raw::sched_getscheduler(pid.map_or(0, Pid::as_raw))
        }
        /// `sched_getcpu(3)`.
        #[inline]
        #[track_caller]
        fn sched_getcpu(&self) -> io::Result<u32> {
            admit!(self, SchedGetcpu);
            raw::sched_getcpu()
        }
        /// `setpriority(2)` `PRIO_PROCESS` of one process or thread.
        #[inline]
        #[track_caller]
        fn setpriority(&self, pid: Pid, nice: i32) -> io::Result<()> {
            admit!(self, Setpriority);
            raw::setpriority(pid.as_raw(), nice)
        }
        /// `getrandom(2)`: the bytes written into `buf`.
        #[inline]
        #[track_caller]
        fn getrandom(&self, buf: &mut [u8], flags: GetrandomFlags) -> io::Result<usize> {
            admit!(self, Getrandom);
            raw::getrandom(buf, flags.bits())
        }
    };
}

pub(super) use process_rows;
