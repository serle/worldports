//! The options [`Fs::open`](super::Fs::open) takes: std's builder, with getters.

use std::{fs, os::unix::fs::OpenOptionsExt as _};

/// How [`Fs::open`](super::Fs::open) opens a file: `std::fs::OpenOptions`'s builder, with a getter for every
/// option, so any world can read what was asked.
///
/// `std::fs::OpenOptions` has no getters: a world that does not open a real file could not tell
/// what a program asked for. This type carries the same options, plus `mode` and
/// `custom_flags` (`O_TMPFILE`, `O_NOFOLLOW`), and converts into std's for a world that does.
///
/// ```
/// use worldports::OpenOptions;
///
/// let mut opts = OpenOptions::new();
/// opts.write(true).create(true).mode(0o640);
/// assert!(opts.is_write() && opts.is_create() && !opts.is_truncate());
/// assert_eq!(opts.mode_bits(), 0o640);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(clippy::struct_excessive_bools, reason = "the options are std's, one flag each")]
pub struct OpenOptions {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
    mode: u32,
    custom_flags: i32,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenOptions {
    /// Returns options with nothing set and mode `0o666`, as `std::fs::OpenOptions::new`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
            mode: 0o666,
            custom_flags: 0,
        }
    }
    /// Sets read access.
    pub const fn read(&mut self, on: bool) -> &mut Self {
        self.read = on;
        self
    }
    /// Sets write access.
    pub const fn write(&mut self, on: bool) -> &mut Self {
        self.write = on;
        self
    }
    /// Sets append mode: every write goes to the end.
    pub const fn append(&mut self, on: bool) -> &mut Self {
        self.append = on;
        self
    }
    /// Truncates the file to length 0 on open.
    pub const fn truncate(&mut self, on: bool) -> &mut Self {
        self.truncate = on;
        self
    }
    /// Creates the file when it does not exist.
    pub const fn create(&mut self, on: bool) -> &mut Self {
        self.create = on;
        self
    }
    /// Creates the file, failing when it exists (`O_EXCL`).
    pub const fn create_new(&mut self, on: bool) -> &mut Self {
        self.create_new = on;
        self
    }
    /// Sets the permission bits a created file gets, before the umask.
    pub const fn mode(&mut self, mode: u32) -> &mut Self {
        self.mode = mode;
        self
    }
    /// Adds `open(2)` flags beyond the options above (`O_TMPFILE`, `O_NOFOLLOW`); the access
    /// mode bits are ignored, as std ignores them.
    pub const fn custom_flags(&mut self, flags: i32) -> &mut Self {
        self.custom_flags = flags;
        self
    }
    /// Returns whether read access was asked for.
    #[must_use]
    pub const fn is_read(&self) -> bool {
        self.read
    }
    /// Returns whether write access was asked for.
    #[must_use]
    pub const fn is_write(&self) -> bool {
        self.write
    }
    /// Returns whether append mode was asked for.
    #[must_use]
    pub const fn is_append(&self) -> bool {
        self.append
    }
    /// Returns whether truncation was asked for.
    #[must_use]
    pub const fn is_truncate(&self) -> bool {
        self.truncate
    }
    /// Returns whether creation was asked for.
    #[must_use]
    pub const fn is_create(&self) -> bool {
        self.create
    }
    /// Returns whether exclusive creation was asked for.
    #[must_use]
    pub const fn is_create_new(&self) -> bool {
        self.create_new
    }
    /// Returns the permission bits a created file gets, before the umask.
    #[must_use]
    pub const fn mode_bits(&self) -> u32 {
        self.mode
    }
    /// Returns the extra `open(2)` flags.
    #[must_use]
    pub const fn custom_flags_bits(&self) -> i32 {
        self.custom_flags
    }
}

/// The same options, for `std::fs::File::options`-style opening on the real filesystem.
impl From<&OpenOptions> for fs::OpenOptions {
    fn from(o: &OpenOptions) -> Self {
        let mut std = Self::new();
        std.read(o.read)
            .write(o.write)
            .append(o.append)
            .truncate(o.truncate)
            .create(o.create)
            .create_new(o.create_new)
            .mode(o.mode)
            .custom_flags(o.custom_flags);
        std
    }
}
