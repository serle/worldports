//! `std::io` over a world's file: [`FileReader`] and [`FileWriter`], the adaptors `Fs::reader` and
//! `Fs::writer` hand out. Each keeps its own position and makes every transfer a positional part
//! call (`fs.read_at`, `fs.write_at`), so a test labels and faults it like any other.

use core::fmt;
use std::io::{self, SeekFrom};

use super::Fs;

/// Moves `pos` as `seek` asks, against a file `len` bytes long (read only for `End`).
fn seek_to(pos: u64, seek: SeekFrom, len: impl FnOnce() -> io::Result<u64>) -> io::Result<u64> {
    let to = match seek {
        SeekFrom::Start(at) => Some(at),
        SeekFrom::Current(by) => pos.checked_add_signed(by),
        SeekFrom::End(by) => len()?.checked_add_signed(by),
    };
    to.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek before the start of the file"))
}

/// An `io::Read + io::Seek` over a world's file, from [`Fs::reader`].
///
/// It starts at offset 0 and shares no cursor with the file or with another adaptor.
pub struct FileReader<'a, F: Fs> {
    fs: &'a F,
    file: &'a F::File,
    pos: u64,
}

impl<'a, F: Fs> FileReader<'a, F> {
    /// Returns a reader of `file` through `fs`, at offset 0.
    #[must_use]
    pub const fn new(fs: &'a F, file: &'a F::File) -> Self {
        Self { fs, file, pos: 0 }
    }
}

impl<F: Fs> io::Read for FileReader<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.fs.read_at(self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<F: Fs> io::Seek for FileReader<'_, F> {
    fn seek(&mut self, seek: SeekFrom) -> io::Result<u64> {
        self.pos = seek_to(self.pos, seek, || Ok(self.fs.fstat(self.file)?.len))?;
        Ok(self.pos)
    }
}

impl<F: Fs> fmt::Debug for FileReader<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileReader").field("pos", &self.pos).finish_non_exhaustive()
    }
}

/// An `io::Write + io::Seek` over a world's file, from [`Fs::writer`].
///
/// It starts at offset 0 and shares no cursor with the file or with another adaptor; on a file
/// opened to append, every write lands at the end whatever the position, as `pwrite(2)` does
/// there.
pub struct FileWriter<'a, F: Fs> {
    fs: &'a F,
    file: &'a F::File,
    pos: u64,
}

impl<'a, F: Fs> FileWriter<'a, F> {
    /// Returns a writer of `file` through `fs`, at offset 0.
    #[must_use]
    pub const fn new(fs: &'a F, file: &'a F::File) -> Self {
        Self { fs, file, pos: 0 }
    }
}

impl<F: Fs> io::Write for FileWriter<'_, F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.fs.write_at(self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
    /// Does nothing: the adaptor buffers nothing, and durability is `Fs::sync_data`'s.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<F: Fs> io::Seek for FileWriter<'_, F> {
    fn seek(&mut self, seek: SeekFrom) -> io::Result<u64> {
        self.pos = seek_to(self.pos, seek, || Ok(self.fs.fstat(self.file)?.len))?;
        Ok(self.pos)
    }
}

impl<F: Fs> fmt::Debug for FileWriter<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileWriter").field("pos", &self.pos).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::io::SeekFrom;

    use super::seek_to;

    /// Every seek lands where `std` lands it, and one before the start is refused.
    #[test]
    fn a_seek_lands_where_std_lands_it() {
        let len = || Ok(100);
        assert_eq!(seek_to(10, SeekFrom::Start(3), len).ok(), Some(3));
        assert_eq!(seek_to(10, SeekFrom::Current(-4), len).ok(), Some(6));
        assert_eq!(seek_to(10, SeekFrom::End(-1), len).ok(), Some(99));
        assert!(seek_to(10, SeekFrom::Current(-11), len).is_err());
    }
}
