//! `LibcPipeReader` and `LibcPipeWriter`: a child's pipe ends, non-blocking, and the process's own
//! standard input read without waiting whatever kind descriptor 0 is.

use core::{
    fmt,
    sync::atomic::{AtomicU8, Ordering},
};
use std::{
    io::{self, IoSlice, IoSliceMut},
    os::fd::{AsFd, BorrowedFd},
    path::Path,
    sync::OnceLock,
};

use crate::{HostDescriptor, Kernel, LibcFd, Linux, descriptor::StaysNonblocking};
use worldports::{Leak, RwFlags, StatxMask};

/// How a reader reads without waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    /// A terminal or named FIFO reopened as its own non-blocking description, which has no
    /// per-call no-wait flag: `read(2)`, and the world keeps the description non-blocking.
    Read,
    /// A duplicate of the process's standard input, a pipe: `preadv2(2)` with `RWF_NOWAIT`, and
    /// a reopen when the kernel refuses that (a named FIFO).
    Nowait,
    /// A duplicate of a socket: `recvfrom(2)` with `MSG_DONTWAIT`.
    Socket,
    /// A duplicate of a regular file, which never waits: `read(2)`.
    File,
    /// A pipe the part made: `preadv2(2)` with `RWF_NOWAIT`, which never waits whatever the
    /// description's own flags say.
    Pipe,
}

impl Kind {
    const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Read,
            1 => Self::Nowait,
            2 => Self::Socket,
            3 => Self::File,
            _ => Self::Pipe,
        }
    }
}

/// A non-blocking byte-stream read end of [`LibcProcesses`](struct@super::LibcProcesses): a
/// child's pipe, or the process's own standard input.
///
/// A standard input that is a terminal or a named FIFO is reopened as a non-blocking description
/// of its own, read with `read(2)`, which has no per-call no-wait flag. `fcntl_setfl` refuses to
/// make it blocking through this reader, but not through an alias of it (`as_fd()`, a duplicate):
/// to the kernel that is a FIFO or a terminal like any other, which a program may make blocking.
/// Made blocking that way, a read through this reader waits for input. Leave its flags alone.
pub struct LibcPipeReader<K: Kernel = Linux> {
    fd: LibcFd<K>,
    kind: AtomicU8,
    /// A named FIFO's own non-blocking description, opened when `RWF_NOWAIT` is refused on it.
    reopened: OnceLock<LibcFd<K>>,
}

/// A non-blocking write end of a child's pipe: each write is `pwritev2(2)` with `RWF_NOWAIT`, so
/// it never waits whatever the description's own flags say.
pub struct LibcPipeWriter<K: Kernel = Linux> {
    fd: LibcFd<K>,
}

impl<K: Kernel> LibcPipeReader<K> {
    /// A pipe end the part made.
    pub(crate) const fn new(fd: LibcFd<K>) -> Self {
        Self::of_kind(fd, Kind::Pipe)
    }

    const fn of_kind(fd: LibcFd<K>, kind: Kind) -> Self {
        Self {
            fd,
            kind: AtomicU8::new(kind as u8),
            reopened: OnceLock::new(),
        }
    }

    /// The process's standard input, by the kind of descriptor 0: a pipe duplicated and read
    /// with `RWF_NOWAIT`, a terminal or FIFO reopened non-blocking, a socket duplicated and read
    /// with `MSG_DONTWAIT`, a file duplicated. Descriptor 0's own flags are never changed.
    pub(crate) fn stdin(k: &K) -> io::Result<Self> {
        // SAFETY: descriptor 0 is open for the process's life unless the program closed it, in
        // which case `statx` answers `EBADF` before anything reads it.
        let zero = unsafe { BorrowedFd::borrow_raw(0) };
        let mode = u32::from(k.statx(zero, StatxMask::MODE)?.mode) & libc::S_IFMT;
        match mode {
            libc::S_IFIFO => {
                // An anonymous pipe (on pipefs) reads with `RWF_NOWAIT`; a named FIFO refuses it,
                // and is reopened as a description of its own. A zero-length read cannot tell
                // them apart: it answers 0 before the flag is checked.
                if k.fstatfs(zero)?.fs_type == PIPEFS_MAGIC {
                    Ok(Self::of_kind(LibcFd::new(k.dup_cloexec(zero)?, k.clone()), Kind::Nowait))
                } else {
                    Ok(Self::of_kind(reopen(k)?, Kind::Read))
                }
            }
            libc::S_IFSOCK => Ok(Self::of_kind(LibcFd::new(k.dup_cloexec(zero)?, k.clone()), Kind::Socket)),
            libc::S_IFREG | libc::S_IFBLK | libc::S_IFDIR => Ok(Self::of_kind(LibcFd::new(k.dup_cloexec(zero)?, k.clone()), Kind::File)),
            _ => Ok(Self::of_kind(reopen(k)?, Kind::Read)),
        }
    }

    /// Reads into `buf` without waiting: `None` when nothing is there.
    pub(crate) fn read(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        let k = self.fd.kernel();
        // `Acquire`: a reader that sees `Read` sees the reopened description stored before it.
        let answer = match Kind::from_u8(self.kind.load(Ordering::Acquire)) {
            Kind::Read | Kind::File => k.read(self.fd().as_fd(), buf),
            Kind::Socket => k.recvfrom(self.fd.as_fd(), buf).map(|(n, _)| n),
            Kind::Pipe => k.preadv2(self.fd.as_fd(), &mut [IoSliceMut::new(buf)], None, RwFlags::NOWAIT),
            Kind::Nowait => match k.preadv2(self.fd.as_fd(), &mut [IoSliceMut::new(buf)], None, RwFlags::NOWAIT) {
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    if self.reopened.get().is_none() {
                        // A second reader racing here opens a description that is dropped.
                        let _ = self.reopened.set(reopen(k)?);
                    }
                    self.kind.store(Kind::Read as u8, Ordering::Release);
                    k.read(self.fd().as_fd(), buf)
                }
                answer => answer,
            },
        };
        match answer {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The descriptor reads go to: the reopened one once there is one.
    fn fd(&self) -> &LibcFd<K> {
        self.reopened.get().unwrap_or(&self.fd)
    }

    /// The descriptor `Host`'s parts read: a reopened description, read with no per-call
    /// no-wait flag, stays non-blocking.
    pub(crate) fn host_descriptor(&self) -> HostDescriptor<'_> {
        // `Acquire`: as `read`'s, so a reader that sees `Read` names the reopened description.
        let stays = match Kind::from_u8(self.kind.load(Ordering::Acquire)) {
            Kind::Read => StaysNonblocking::Yes,
            Kind::Nowait | Kind::Socket | Kind::File | Kind::Pipe => StaysNonblocking::Unchecked,
        };
        HostDescriptor::keeping(self.fd().as_fd(), stays)
    }
}

/// `PIPEFS_MAGIC`: the file system of anonymous pipes.
const PIPEFS_MAGIC: u64 = 0x5049_5045;

/// `openat` of `/proc/self/fd/0`, read-only, non-blocking, never the controlling terminal: a
/// description of its own, so descriptor 0's stays as it is.
fn reopen<K: Kernel>(k: &K) -> io::Result<LibcFd<K>> {
    let flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC;
    Ok(LibcFd::new(k.openat(None, Path::new("/proc/self/fd/0"), flags, 0)?, k.clone()))
}

impl<K: Kernel> LibcPipeWriter<K> {
    /// A pipe end the part made.
    pub(crate) const fn new(fd: LibcFd<K>) -> Self {
        Self { fd }
    }

    /// Writes what fits of `buf` without waiting: `None` when the pipe is full.
    pub(crate) fn write(&self, buf: &[u8]) -> io::Result<Option<usize>> {
        match self.fd.kernel().pwritev2(self.fd.as_fd(), &[IoSlice::new(buf)], None, RwFlags::NOWAIT) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl<K: Kernel> AsFd for LibcPipeReader<K> {
    /// The descriptor a wait polls: the reopened one once there is one.
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd().as_fd()
    }
}

impl<K: Kernel> AsFd for LibcPipeWriter<K> {
    #[inline]
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl<K: Kernel> Leak for LibcPipeReader<K> {}
impl<K: Kernel> Leak for LibcPipeWriter<K> {}

impl<K: Kernel> fmt::Debug for LibcPipeReader<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcPipeReader")
            .field("fd", &self.as_fd())
            .field("kind", &Kind::from_u8(self.kind.load(Ordering::Relaxed)))
            .finish()
    }
}

impl<K: Kernel> fmt::Debug for LibcPipeWriter<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibcPipeWriter").field("fd", &self.fd.as_fd()).finish()
    }
}
