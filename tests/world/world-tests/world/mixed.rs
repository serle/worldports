//! A double's part beside the host's: the impls a double writes, and the `EBADF` a
//! cross-part call with its handle answers.
//!
//! Doors: `os.fcntl_getfd`, `os.dup`, `os.poll` (with a double's handle).

use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

use outside::{MemDir, MemFile, MemFs, Token};
use worldports::{AsDescriptor, Clock, Descriptors, DirEntry, Fs, Metadata, OpenOptions, Os, PollFd, PollFlags, World};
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

impl io::Read for MixFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl io::Write for MixFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl io::Seek for MixFile {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl Descriptors for MixFs {
    type Descriptor<'a> = Option<Token>;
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

impl Fs for MixFs {
    type File = MixFile;
    type Dir = MixDir;

    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<MixFile> {
        self.0.open(path, opts).map(MixFile)
    }

    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<MixDir> {
        self.0.open_dir(path).map(MixDir)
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
fn polling_a_doubles_file_marks_it_not_open_and_does_not_wait() {
    let w = parts! { fs: MixFs::default() };
    w.fs().write("/spx.last", "6050.25").expect("in memory");
    let file = w.fs().open("/spx.last", OpenOptions::new().read(true)).expect("in memory");
    let (a, _b) = w.os().unix_pair().expect("a pair");
    let mut fds = [PollFd::new(&file, PollFlags::IN), PollFd::new(&a, PollFlags::OUT)];
    let far = w.clock().now() + Duration::from_secs(3600);
    assert_eq!(w.os().poll(&mut fds, Some(far)).expect("poll"), 2);
    assert_eq!(fds[0].revents(), PollFlags::NVAL);
    assert!(fds[1].revents().contains(PollFlags::OUT));

    // Alone, it still ends the poll at once rather than at the deadline.
    let mut alone = [PollFd::new(&file, PollFlags::IN)];
    let started = Instant::now();
    assert_eq!(w.os().poll(&mut alone, Some(w.clock().now() + Duration::from_secs(2))).expect("poll"), 1);
    assert!(started.elapsed() < Duration::from_secs(1), "waited {:?}", started.elapsed());
}

#[test]
fn a_poll_past_the_stack_set_answers_as_a_small_one() {
    let (a, _b) = Host.os().unix_pair().expect("a pair");
    let mut fds: Vec<_> = (0..100).map(|_| PollFd::new(&a, PollFlags::OUT)).collect();
    assert_eq!(Host.os().poll(&mut fds, Some(Host.clock().now())).expect("poll"), 100);
    assert!(fds.iter().all(|p| p.revents().contains(PollFlags::OUT)));
}
