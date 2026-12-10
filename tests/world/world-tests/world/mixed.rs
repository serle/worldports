//! A double's part beside the host's: the impls a double writes, and the `EBADF` a
//! cross-part call with its handle answers.
//!
//! Doors: `os.fcntl_getfd`, `os.dup`, `os.poll`, `os.poll_by` (with a double's handle).

use std::{
    io,
    num::NonZeroUsize,
    path::Path,
    time::{Duration, Instant},
};

use outside::{MemDir, MemFile, MemFs, Token};
use worldports::{AsDescriptor, Clock, Descriptors, DirEntry, Fs, Interest, LibraryFd, Metadata, Net, OpenOptions, Os, PollEntry, Reach, Readiness, Scheduled, Threads, World};
use worldports_host::{Host, foreign_part, parts};

/// The in-memory files of [`MemFs`], made fit to sit beside the host's `Os`: its own two
/// `AsDescriptor` impls and one `foreign_part!` are all a double writes to mix with the host's
/// parts.
#[derive(Clone, Debug, Default)]
pub struct MixFs(pub MemFs);

/// A file of [`MixFs`].
#[derive(Debug)]
pub struct MixFile(MemFile);

/// A directory of [`MixFs`].
#[derive(Debug)]
pub struct MixDir(MemDir);

impl worldports::Leak for MixFile {}
impl worldports::Leak for MixDir {}

impl Descriptors for MixFs {
    type Descriptor<'a> = Option<Token>;
    fn library_descriptor(_: &LibraryFd<'_>) -> Option<Token> {
        None
    }
}

impl AsDescriptor<MixFs> for MixFile {
    fn as_descriptor(&self) -> Option<Token> {
        Some(AsDescriptor::<MemFs>::as_descriptor(&self.0))
    }
}

impl AsDescriptor<MixFs> for MixDir {
    fn as_descriptor(&self) -> Option<Token> {
        Some(AsDescriptor::<MemFs>::as_descriptor(&self.0))
    }
}

// The double's handles, as the host's parts read them: not a descriptor there; the host's
// handles, as the double reads them: none of its own.
foreign_part! { part: MixFs, resources: [MixFile, MixDir] }

impl<T: Threads> Scheduled<T> for MixFs {}

impl Fs for MixFs {
    type File = MixFile;
    type Dir = MixDir;

    fn reach(&self) -> Reach {
        // SAFETY: every call goes to the in-memory `MemFs`; none reaches a device.
        unsafe { Reach::simulated_by::<Self>() }
    }

    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<MixFile> {
        self.0.open(path, opts).map(MixFile)
    }

    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<MixDir> {
        self.0.open_dir(path).map(MixDir)
    }

    fn read_at(&self, file: &MixFile, buf: &mut [u8], at: u64) -> io::Result<usize> {
        self.0.read_at(&file.0, buf, at)
    }

    fn write_at(&self, file: &MixFile, bytes: &[u8], at: u64) -> io::Result<usize> {
        self.0.write_at(&file.0, bytes, at)
    }

    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        self.0.read(path)
    }

    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        self.0.write(path, bytes)
    }

    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
        self.0.read_dir(path)
    }

    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        self.0.metadata(path)
    }

    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.0.create_dir_all(path)
    }

    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.0.remove_file(path)
    }

    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        self.0.rename(from, to)
    }
}

#[test]
fn a_doubles_file_beside_the_hosts_os_is_a_bad_descriptor_there() {
    let w = parts! { fs: MixFs::default() };
    w.fs().write("/spx.last", "6050.25").expect("in memory");
    let file = w.fs().open("/spx.last", OpenOptions::new().read(true)).expect("in memory");
    assert_eq!(w.os().fcntl_getfd(&file).unwrap_err().raw_os_error(), Some(libc::EBADF));
    assert_eq!(w.os().dup(&file).map(drop).unwrap_err().raw_os_error(), Some(libc::EBADF));
    assert_eq!(w.fs().read_to_string("/spx.last").expect("in memory"), "6050.25");
}

#[test]
fn polling_a_doubles_file_marks_it_in_error_and_does_not_wait() {
    let w = parts! { fs: MixFs::default() };
    w.fs().write("/spx.last", "6050.25").expect("in memory");
    let file = w.fs().open("/spx.last", OpenOptions::new().read(true)).expect("in memory");
    let (a, _b) = w.net().unix_seqpacket_pair().expect("a pair");
    let mut fds = [PollEntry::new(&file, Interest::READABLE), PollEntry::new(&a, Interest::WRITABLE)];
    let far = w.clock().now() + Duration::from_secs(3600);
    assert_eq!(w.os().poll_by(&mut fds, far).expect("poll").map(NonZeroUsize::get), Some(2));
    assert_eq!(fds[0].readiness, Readiness::ERROR);
    assert!(fds[1].readiness.contains(Readiness::WRITABLE));

    // Alone, it still ends the poll at once rather than at the deadline.
    let mut alone = [PollEntry::new(&file, Interest::READABLE)];
    let started = Instant::now();
    assert_eq!(w.os().poll_by(&mut alone, w.clock().now() + Duration::from_secs(2)).expect("poll").map(NonZeroUsize::get), Some(1));
    assert!(started.elapsed() < Duration::from_secs(1), "waited {:?}", started.elapsed());
}

#[test]
fn a_poll_past_the_stack_set_answers_as_a_small_one() {
    let (a, _b) = Host.net().unix_seqpacket_pair().expect("a pair");
    let mut fds: Vec<_> = (0..100).map(|_| PollEntry::new(&a, Interest::WRITABLE)).collect();
    assert_eq!(Host.os().poll(&mut fds).expect("poll").map(NonZeroUsize::get), Some(100));
    assert!(fds.iter().all(|p| p.readiness.contains(Readiness::WRITABLE)));
}
