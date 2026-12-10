//! `Token`: what every part of the bench reads from a resource, in place of a descriptor.

use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::MemFs;

/// A resource's number, unique in the process: the bench's descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Token(pub u64);

impl Token {
    /// Returns a number no other resource has.
    #[must_use]
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns a new number naming `open` to every part, until [`Token::close`].
    pub(crate) fn open(open: Open) -> Self {
        let token = Self::next();
        table().insert(token, open);
        token
    }

    /// Forgets what this number names: the resource is closed.
    pub(crate) fn close(self) {
        table().remove(&self);
    }

    /// Runs `f` on what this number names: `EBADF` when it names nothing open, as Linux answers a
    /// descriptor it does not know.
    pub(crate) fn with<T>(self, f: impl FnOnce(&Open) -> io::Result<T>) -> io::Result<T> {
        let open = table().get(&self).cloned().ok_or_else(|| io::Error::from_raw_os_error(EBADF))?;
        f(&open)
    }
}

/// Linux's "bad descriptor" (`EBADF`).
const EBADF: i32 = 9;

/// What an open token names, so a part reads a resource another part made, as the kernel's open
/// file table lets every system call read any descriptor.
#[derive(Clone, Debug)]
pub(crate) enum Open {
    /// A file of a [`MemFs`] tree, by its path.
    File(MemFs, PathBuf),
    /// A directory of a [`MemFs`] tree.
    Dir(MemFs, PathBuf),
    /// Bytes with no name: a memfd.
    Anon(Arc<Mutex<Vec<u8>>>),
}

/// The bench's open file table.
fn table() -> MutexGuard<'static, BTreeMap<Token, Open>> {
    static TABLE: Mutex<BTreeMap<Token, Open>> = Mutex::new(BTreeMap::new());
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes `Descriptors` for each of the bench's parts, and `AsDescriptor` of each part for each
/// of its resources: every resource crosses to every part, as a real descriptor does.
macro_rules! bench_descriptors {
    (parts: [$($part:ty),*], resources: $res:tt) => {
        $(
            impl worldports::Descriptors for $part {
                type Descriptor<'a> = $crate::Token where Self: 'a;
                fn library_descriptor(_: &worldports::LibraryFd<'_>) -> $crate::Token {
                    $crate::Token(0) // no resource of the bench: every call refuses it
                }
            }
            bench_descriptors!(@each $part, $res);
        )*
    };
    (@each $part:ty, [$($res:ty),*]) => {
        $(
            impl worldports::AsDescriptor<$part> for $res {
                fn as_descriptor(&self) -> $crate::Token {
                    self.token()
                }
            }
        )*
    };
}

bench_descriptors! {
    parts: [MemFs, crate::MemOs, crate::MemShm],
    resources: [crate::MemFile, crate::MemDir, crate::HeapMapping, crate::MemFd, crate::HeapRegion, crate::MemRing]
}

/// The bench has no network, starts no process and catches no signal: each of its resources is
/// a descriptor of the three stand-ins, which refuse every call.
macro_rules! no_net {
    ($($res:ty),*) => {$(
        impl worldports::AsDescriptor<worldports::NoNet> for $res {
            fn as_descriptor(&self) {}
        }
        impl worldports::AsDescriptor<worldports::NoProcesses> for $res {
            fn as_descriptor(&self) {}
        }
        impl worldports::AsDescriptor<worldports::NoSignals> for $res {
            fn as_descriptor(&self) {}
        }
    )*};
}

no_net!(crate::MemFile, crate::MemDir, crate::HeapMapping, crate::MemFd, crate::HeapRegion);

/// A pidfd of the bench's `Os` names a process to the signals stand-in, which refuses to signal it.
impl worldports::AsPidfd<worldports::NoSignals> for crate::MemFd {}
