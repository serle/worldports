//! `Kernel`'s rows for child processes: the spawn, the pipes, the waits on a pidfd, and `_exit`.

/// Expands to `Kernel`'s rows for child processes.
macro_rules! spawn_rows {
    () => {
        /// `pidfd_spawn(3)` of `plan`, answering the child's pidfd. A command with a parent-death
        /// signal takes the written-out `clone(2)` start instead, which sets the signal in the
        /// child before `execve`; so does every command while the kernel reaps this process's
        /// children itself (`SIGCHLD` ignored, or `SA_NOCLDWAIT`). That start answers the child's
        /// PID too. `None` leaves it to [`pidfd_getpid`](Self::pidfd_getpid), which a child
        /// already reaped answers `ESRCH`.
        #[inline]
        #[track_caller]
        fn pidfd_spawn(&self, plan: &SpawnPlan<'_>) -> io::Result<(OwnedFd, Option<Pid>)> {
            admit!(self, PidfdSpawn);
            raw_spawn::spawn(plan)
        }
        /// The PID behind `pidfd`, as `pidfd_getpid(3)` answers it, read by `ioctl(PIDFD_GET_INFO)`
        /// with no `/proc`.
        #[inline]
        #[track_caller]
        fn pidfd_getpid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Pid> {
            admit!(self, PidfdGetpid);
            raw_spawn::pidfd_getpid(pidfd)
        }
        /// `pipe2(2)`, close-on-exec: the read end, then the write end.
        #[inline]
        #[track_caller]
        fn pipe2(&self) -> io::Result<(OwnedFd, OwnedFd)> {
            admit!(self, Pipe2);
            raw_spawn::pipe2()
        }
        /// `waitid(2)` of the child behind `pidfd` with `WEXITED | WNOHANG`: `None` while it runs.
        #[inline]
        #[track_caller]
        fn waitid(&self, pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
            admit!(self, Waitid);
            raw_spawn::waitid(pidfd)
        }
        /// `ioctl(PIDFD_GET_INFO)` with `PIDFD_INFO_EXIT`: how the process ended, `None` while the
        /// answer's mask lacks the bit.
        #[inline]
        #[track_caller]
        fn pidfd_get_info(&self, pidfd: BorrowedFd<'_>) -> io::Result<Option<ExitStatus>> {
            admit!(self, PidfdGetInfo);
            raw_spawn::pidfd_get_info(pidfd)
        }
        /// `pidfd_send_signal(2)`, with no `siginfo`.
        #[inline]
        #[track_caller]
        fn pidfd_send_signal(&self, pidfd: BorrowedFd<'_>, signal: Signal) -> io::Result<()> {
            admit!(self, PidfdSendSignal);
            raw_spawn::pidfd_send_signal(pidfd, signal)
        }
        /// `_exit(2)`.
        #[inline]
        #[track_caller]
        fn exit(&self, code: u8) -> ! {
            admit!(@sure self, Exit);
            raw_spawn::exit(code)
        }
    };
}

pub(super) use spawn_rows;
