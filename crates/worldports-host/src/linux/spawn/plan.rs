//! `Prepared`: a spawn plan turned into what the C library and the raw start read: C strings,
//! null-terminated pointer arrays, the descriptor moves, and the numbers to close.

use core::{
    ffi::{c_char, c_int},
    mem::MaybeUninit,
    ptr,
};
use std::{
    collections::BTreeSet,
    ffi::{CString, OsStr},
    io,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    vec::Vec,
};

use super::super::os::owned;
use crate::SpawnPlan;
use worldports::ProcessGroup;

/// Every C value a start reads, built in the parent before it: the child of the written-out
/// start shares the parent's memory and may not allocate.
pub(crate) struct Prepared {
    path: CString,
    _args: Vec<CString>,
    argv: Vec<*const c_char>,
    _env: Vec<CString>,
    envp: Vec<*const c_char>,
    cwd: Option<CString>,
    /// `(source, target)`: each descriptor the child gets, at its number. No source is another
    /// move's target.
    moves: Vec<[c_int; 2]>,
    /// The runs of numbers from 3 to the highest target that are no target, each `[low, high]`
    /// inclusive: closed in the child.
    gaps: Vec<[c_int; 2]>,
    /// Every number from here up is closed in the child.
    close_from: c_int,
    /// The group to join (`0`: a new one led by the child), or none.
    group: Option<libc::pid_t>,
    /// Duplicates made to move a source clear of another move's target; open until the start.
    _clear: Vec<OwnedFd>,
}

/// A C string of `s`, or `InvalidInput` when it holds a NUL.
fn c_string(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a command's string holds a NUL byte"))
}

/// The null-terminated array of `strings`' pointers.
fn pointers(strings: &[CString]) -> Vec<*const c_char> {
    strings.iter().map(|s| s.as_ptr()).chain([ptr::null()]).collect()
}

impl Prepared {
    /// Builds the C values of `plan`, moving any source that sits at another move's target above
    /// every target (`F_DUPFD_CLOEXEC`).
    pub(crate) fn new(plan: &SpawnPlan<'_>) -> io::Result<Self> {
        let cmd = plan.command;
        let path = c_string(plan.path.as_os_str())?;
        let args: Vec<CString> = [cmd.program.as_os_str()]
            .into_iter()
            .chain(cmd.args.iter().map(|a| a.as_os_str()))
            .map(c_string)
            .collect::<io::Result<_>>()?;
        let env: Vec<CString> = plan
            .env
            .iter()
            .map(|(k, v)| {
                let mut kv = k.clone();
                kv.push("=");
                kv.push(v);
                c_string(&kv)
            })
            .collect::<io::Result<_>>()?;
        let cwd = cmd.cwd.as_deref().map(|d| c_string(d.as_os_str())).transpose()?;
        let targets: BTreeSet<c_int> = plan
            .fds
            .iter()
            .map(|&(_, n)| c_int::try_from(n).map_err(|_| io::Error::from_raw_os_error(libc::EBADF)))
            .collect::<io::Result<_>>()?;
        let highest = targets.last().copied().unwrap_or(2).max(2);
        let above = highest.checked_add(1).ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
        let mut clear = Vec::new();
        let mut moves = Vec::with_capacity(plan.fds.len());
        for &(fd, n) in plan.fds {
            let target = c_int::try_from(n).map_err(|_| io::Error::from_raw_os_error(libc::EBADF))?;
            let mut source = fd.as_raw_fd();
            if source != target && targets.contains(&source) {
                // SAFETY: `F_DUPFD_CLOEXEC` reads no memory.
                let raw = unsafe { libc::fcntl(source, libc::F_DUPFD_CLOEXEC, above) };
                // SAFETY: its answer is a new descriptor nobody else owns.
                let dup = unsafe { owned(raw) }?;
                source = dup.as_raw_fd();
                clear.push(dup);
            }
            moves.push([source, target]);
        }
        let mut gaps = Vec::with_capacity(targets.len());
        let mut next = 3;
        for &t in &targets {
            if t > next {
                gaps.push([next, t - 1]);
            }
            next = t + 1;
        }
        let group = match cmd.process_group {
            ProcessGroup::New => Some(0),
            ProcessGroup::Join(g) => Some(g.as_raw()),
            _ => None,
        };
        Ok(Self {
            argv: pointers(&args),
            envp: pointers(&env),
            path,
            _args: args,
            _env: env,
            cwd,
            moves,
            gaps,
            close_from: above,
            group,
            _clear: clear,
        })
    }

    pub(crate) fn path(&self) -> *const c_char {
        self.path.as_ptr()
    }

    pub(crate) const fn argv(&self) -> *const *const c_char {
        self.argv.as_ptr()
    }

    pub(crate) const fn envp(&self) -> *const *const c_char {
        self.envp.as_ptr()
    }

    pub(crate) fn cwd(&self) -> Option<&CString> {
        self.cwd.as_ref()
    }

    pub(crate) fn moves(&self) -> &[[c_int; 2]] {
        &self.moves
    }

    pub(crate) fn gaps(&self) -> &[[c_int; 2]] {
        &self.gaps
    }

    pub(crate) const fn close_from(&self) -> c_int {
        self.close_from
    }

    pub(crate) const fn group(&self) -> Option<libc::pid_t> {
        self.group
    }

    /// The file actions of `pidfd_spawn`: each move (`dup2`, which clears close-on-exec when a
    /// source is its own target), each gap closed, everything above the highest target closed,
    /// then the directory.
    pub(crate) fn file_actions(&self) -> io::Result<FileActions> {
        let mut actions = FileActions::new()?;
        for &[source, target] in &self.moves {
            // SAFETY: `actions` is initialised; the call copies two numbers.
            spawn_check(unsafe { libc::posix_spawn_file_actions_adddup2(actions.as_mut_ptr(), source, target) })?;
        }
        // `posix_spawn` has no action that closes a range below the highest passed number (the
        // tail above it is one `closefrom`): one close per number of each gap, fewer than 2^20
        // as every number was checked below that.
        for n in self.gaps.iter().flat_map(|&[lo, hi]| lo..=hi) {
            // SAFETY: as above; a number not open in the child is ignored there.
            spawn_check(unsafe { libc::posix_spawn_file_actions_addclose(actions.as_mut_ptr(), n) })?;
        }
        // SAFETY: as above.
        spawn_check(unsafe { libc::posix_spawn_file_actions_addclosefrom_np(actions.as_mut_ptr(), self.close_from) })?;
        if let Some(dir) = &self.cwd {
            // SAFETY: as above; glibc copies the path.
            spawn_check(unsafe { libc::posix_spawn_file_actions_addchdir_np(actions.as_mut_ptr(), dir.as_ptr()) })?;
        }
        Ok(actions)
    }

    /// The attributes of `pidfd_spawn`: every signal at its default, an empty mask, and the
    /// process group.
    pub(crate) fn attributes(&self) -> io::Result<SpawnAttrs> {
        let mut attrs = SpawnAttrs::new()?;
        let mut all = MaybeUninit::<libc::sigset_t>::uninit();
        let mut none = MaybeUninit::<libc::sigset_t>::uninit();
        // SAFETY: each call fills the set it is given, which is live and writable.
        unsafe {
            libc::sigfillset(all.as_mut_ptr());
        }
        // SAFETY: as above.
        unsafe {
            libc::sigemptyset(none.as_mut_ptr());
        }
        #[expect(clippy::cast_possible_truncation, reason = "the flags are small constants that fit a `short`")]
        let mut flags = (libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETSIGMASK) as libc::c_short;
        if let Some(group) = self.group {
            // SAFETY: `attrs` is initialised; the call copies a number.
            spawn_check(unsafe { libc::posix_spawnattr_setpgroup(attrs.as_mut_ptr(), group) })?;
            #[expect(clippy::cast_possible_truncation, reason = "a small constant that fits a `short`")]
            {
                flags |= libc::POSIX_SPAWN_SETPGROUP as libc::c_short;
            }
        }
        // SAFETY: `attrs` is initialised and `all` was filled above; the call copies the set.
        spawn_check(unsafe { libc::posix_spawnattr_setsigdefault(attrs.as_mut_ptr(), all.as_ptr()) })?;
        // SAFETY: as above, with `none`.
        spawn_check(unsafe { libc::posix_spawnattr_setsigmask(attrs.as_mut_ptr(), none.as_ptr()) })?;
        // SAFETY: `attrs` is initialised.
        spawn_check(unsafe { libc::posix_spawnattr_setflags(attrs.as_mut_ptr(), flags) })?;
        Ok(attrs)
    }
}

/// A `posix_spawn_*` answer: an error number, 0 on success.
fn spawn_check(err: c_int) -> io::Result<()> {
    if err == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(err)) }
}

/// Writes an owned, initialised spawn object, destroyed when dropped.
macro_rules! spawn_object {
    ($(#[$doc:meta])* $name:ident($raw:ty), $init:ident, $destroy:ident) => {
        $(#[$doc])*
        pub(crate) struct $name(Box<MaybeUninit<$raw>>);
        impl $name {
            fn new() -> io::Result<Self> {
                let mut boxed = Box::new(MaybeUninit::<$raw>::uninit());
                // SAFETY: the box is live and writable; the call initialises it.
                spawn_check(unsafe { libc::$init(boxed.as_mut_ptr()) })?;
                Ok(Self(boxed))
            }
            pub(crate) fn as_ptr(&self) -> *const $raw {
                self.0.as_ptr()
            }
            fn as_mut_ptr(&mut self) -> *mut $raw {
                self.0.as_mut_ptr()
            }
        }
        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: `new` initialised it, and it is destroyed once.
                unsafe {
                    libc::$destroy(self.0.as_mut_ptr());
                }
            }
        }
    };
}

spawn_object!(
    /// `posix_spawn_file_actions_t`.
    FileActions(libc::posix_spawn_file_actions_t),
    posix_spawn_file_actions_init,
    posix_spawn_file_actions_destroy
);
spawn_object!(
    /// `posix_spawnattr_t`.
    SpawnAttrs(libc::posix_spawnattr_t),
    posix_spawnattr_init,
    posix_spawnattr_destroy
);
