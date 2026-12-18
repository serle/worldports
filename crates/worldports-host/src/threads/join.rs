//! `LibcThreads`' threads: the shared state of one thread (its park permit, its done word, its
//! thread pidfd), the `Thread` and `JoinHandle` over it, and the thread-local guard that marks
//! the end.

use core::{
    cell::{Cell, OnceCell},
    fmt,
    sync::atomic::{
        AtomicI32, AtomicU32,
        Ordering::{AcqRel, Acquire, Release},
    },
};
use std::{
    io,
    os::fd::{FromRawFd, IntoRawFd, OwnedFd},
    sync::Arc,
    thread,
};

use crate::{
    HostForkGuard, Kernel, Leaked, Linux,
    kernel::{self, released},
    linux::os as raw,
};
use worldports::{ForkGuard, KernelFeature, Leak};

/// The pidfd slot before the thread has stored its pidfd.
const PENDING: i32 = -1;
/// The pidfd slot once the handle is gone: the thread closes the pidfd it opens.
const DETACHED: i32 = -2;
/// The pidfd slot of a thread whose kernel refused `pidfd_open`.
const REFUSED: i32 = -3;
/// The pidfd slot of a thread whose `pidfd_open` failed (out of descriptors).
const FAILED: i32 = -4;

/// One thread's shared state.
pub(crate) struct Inner {
    /// The park permit: 1 when an `unpark` gave one.
    pub(crate) permit: AtomicU32,
    /// 1 once the thread's Rust thread-locals are dropped: its value is ready.
    pub(crate) done: AtomicU32,
    /// The thread's pidfd, or one of the slot's marks.
    pidfd: AtomicI32,
    /// The thread's id, once it has started; 0 before.
    tid: AtomicI32,
    /// The thread's name, if it has one.
    name: Option<Box<str>>,
}

impl Inner {
    fn new(name: Option<&str>) -> Self {
        Self {
            permit: AtomicU32::new(0),
            done: AtomicU32::new(0),
            pidfd: AtomicI32::new(PENDING),
            tid: AtomicI32::new(0),
            name: name.map(Box::from),
        }
    }
}

/// What `join_by` waits on once the done word is set.
pub(crate) enum Pidfd {
    /// The thread's pidfd: readable once the thread has fully exited.
    Open(i32),
    /// The kernel refused `pidfd_open`: the join answers `Unsupported`.
    Refused,
    /// No pidfd (out of descriptors): std's `join` may wait for the C destructors.
    None,
}

thread_local! {
    /// The guard that marks the thread's end: registered before any other thread-local of the
    /// thread, so it drops after every other Rust thread-local.
    static END: Cell<Option<End>> = const { Cell::new(None) };
    /// The calling thread's shared state, made at its first `current` if the thread was not
    /// started by `spawn`.
    static CURRENT: OnceCell<Arc<Inner>> = const { OnceCell::new() };
}

/// Sets the done word and wakes the joiner when dropped.
struct End(Arc<Inner>);

impl Drop for End {
    fn drop(&mut self) {
        self.0.done.store(1, Release);
        raw::futex_wake(&self.0.done, u32::MAX);
    }
}

/// A thread of [`LibcThreads`](struct@super::LibcThreads), to unpark.
#[derive(Clone)]
pub struct LibcThread(pub(crate) Arc<Inner>);

impl LibcThread {
    /// Returns the calling thread.
    pub(crate) fn current() -> Self {
        Self(
            CURRENT
                .try_with(|c| Arc::clone(c.get_or_init(|| Arc::new(Inner::new(thread::current().name())))))
                .unwrap_or_else(|_| Arc::new(Inner::new(None))),
        )
    }
}

impl fmt::Debug for LibcThread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcThread").field("name", &self.0.name).finish()
    }
}

/// A thread started by [`LibcThreads`](struct@super::LibcThreads), joined once. Dropped unjoined,
/// it detaches the thread, and a thread still running is reported to the kernel as
/// [`Leaked::Detached`].
pub struct LibcJoinHandle<R, K: Kernel = Linux> {
    pub(crate) std: Option<thread::JoinHandle<R>>,
    pub(crate) thread: LibcThread,
    pub(crate) guard: HostForkGuard,
    pub(crate) kernel: K,
}

/// Starts thread `name` running `f` with `std::thread`, after its end guard, its `current` and
/// its pidfd are in place.
pub(crate) fn start<F, R, K>(kernel: &K, name: &str, f: F) -> io::Result<LibcJoinHandle<R, K>>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
    K: Kernel,
{
    let inner = Arc::new(Inner::new(Some(name)));
    let (theirs, their_kernel) = (Arc::clone(&inner), kernel.clone());
    let std = thread::Builder::new().name(name.to_owned()).spawn(move || {
        END.with(|e| e.set(Some(End(Arc::clone(&theirs)))));
        let _ = CURRENT.with(|c| c.set(Arc::clone(&theirs)));
        store_pidfd(&their_kernel, &theirs);
        f()
    })?;
    Ok(LibcJoinHandle {
        std: Some(std),
        thread: LibcThread(inner),
        guard: HostForkGuard::new(),
        kernel: kernel.clone(),
    })
}

/// Opens the calling thread's own pidfd into its slot, or marks why there is none. A handle
/// dropped first has left the slot `DETACHED`, and the thread closes the pidfd itself. Below a
/// floor without thread pidfds the slot is `FAILED`: the join takes its no-pidfd path.
fn store_pidfd<K: Kernel>(kernel: &K, inner: &Inner) {
    let tid = kernel.gettid();
    inner.tid.store(tid.as_raw(), Release);
    if kernel::has(kernel, KernelFeature::ThreadPidfd).is_err() {
        let _ = inner.pidfd.compare_exchange(PENDING, FAILED, AcqRel, Acquire);
        return;
    }
    let mark = match kernel.pidfd_open_thread(tid) {
        Ok(fd) => {
            let raw_fd = fd.into_raw_fd();
            if inner.pidfd.compare_exchange(PENDING, raw_fd, AcqRel, Acquire).is_ok() {
                return;
            }
            // SAFETY: `raw_fd` came from `into_raw_fd` above and was stored nowhere: the
            // exchange failed, so this is its one owner.
            let _ = kernel.close(unsafe { OwnedFd::from_raw_fd(raw_fd) });
            return;
        }
        Err(e) if e.kind() == io::ErrorKind::Unsupported => REFUSED,
        Err(_) => FAILED,
    };
    let _ = inner.pidfd.compare_exchange(PENDING, mark, AcqRel, Acquire);
}

impl<R, K: Kernel> LibcJoinHandle<R, K> {
    /// Answers `InvalidInput` for a handle already joined, and `Forked` in a forked child.
    pub(crate) fn check(&self) -> io::Result<()> {
        if self.std.is_none() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the thread was already joined"));
        }
        self.guard.check().map_err(io::Error::other)
    }

    /// Whether the thread's Rust thread-locals are dropped, so its value is ready.
    pub(crate) fn done(&self) -> bool {
        self.thread.0.done.load(Acquire) == 1
    }

    /// The done word, to wait on.
    pub(crate) fn done_word(&self) -> &AtomicU32 {
        &self.thread.0.done
    }

    /// The thread's id; 0 before it has started.
    pub(crate) fn tid(&self) -> i32 {
        self.thread.0.tid.load(Acquire)
    }

    /// The thread's pidfd as it stands once the done word is set.
    pub(crate) fn pidfd(&self) -> Pidfd {
        match self.thread.0.pidfd.load(Acquire) {
            REFUSED => Pidfd::Refused,
            fd if fd >= 0 => Pidfd::Open(fd),
            _ => Pidfd::None,
        }
    }

    /// Joins with std's `join`, which returns at once once the pidfd is readable, and closes the
    /// pidfd.
    pub(crate) fn finish(&mut self) -> thread::Result<R> {
        let std = self.std.take().unwrap_or_else(|| unreachable!("`check` refused a joined handle"));
        let joined = std.join();
        self.close_pidfd(PENDING);
        joined
    }

    /// Takes the pidfd out of its slot, leaving `mark`, and closes it.
    fn close_pidfd(&self, mark: i32) {
        let fd = self.thread.0.pidfd.swap(mark, AcqRel);
        if fd >= 0 {
            // SAFETY: the slot held the descriptor the thread opened and stored, and the swap
            // took it out, so this is its one owner.
            let _ = self.kernel.close(unsafe { OwnedFd::from_raw_fd(fd) });
        }
    }

    /// Detaches the thread: closes its pidfd now, or leaves the slot `DETACHED` for the thread.
    fn detach(&mut self) {
        if self.std.take().is_some() {
            self.close_pidfd(DETACHED);
        }
    }

    /// The thread's name.
    fn name(&self) -> &str {
        self.thread.0.name.as_deref().unwrap_or("")
    }
}

impl<R, K: Kernel> Drop for LibcJoinHandle<R, K> {
    fn drop(&mut self) {
        // Joined or kept: nothing is left to release.
        let Some(std) = self.std.take() else { return };
        if self.guard.is_forked() {
            // The thread is not in this process: its handle and this process's copy of its
            // pidfd are given up straight through the system, and no kernel is told.
            drop(std);
            let fd = self.thread.0.pidfd.swap(DETACHED, AcqRel);
            if fd >= 0 {
                // SAFETY: as in `close_pidfd`: the swap took the descriptor out of its slot, so
                // this is its one owner in this process.
                drop(unsafe { OwnedFd::from_raw_fd(fd) });
            }
            return;
        }
        released(&self.kernel, "LibcJoinHandle::drop", false, &|f| write!(f, "{:?}", self.thread), || {
            if !self.done() {
                self.kernel.leak(Leaked::Detached { name: self.name() });
            }
            drop(std);
            self.close_pidfd(DETACHED);
            Ok(())
        });
    }
}

impl<R, K: Kernel> Leak for LibcJoinHandle<R, K> {
    fn leak(mut self) {
        self.kernel.leak(Leaked::Thread { name: self.name() });
        self.detach();
    }
}

impl<R, K: Kernel> fmt::Debug for LibcJoinHandle<R, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcJoinHandle").field("name", &self.name()).field("joined", &self.std.is_none()).finish()
    }
}
