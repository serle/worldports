//! Opening a library set: its list object written to a memory file, which the dynamic linker
//! opens by the file's path under `/proc`.

use core::{
    ffi::{CStr, c_int},
    sync::atomic::{AtomicU64, Ordering},
};
use std::{
    borrow::ToOwned,
    boxed::Box,
    ffi::CString,
    format, io,
    os::fd::{AsFd, AsRawFd, IntoRawFd, OwnedFd},
    string::String,
};

use worldports::{Library, LoadFailure, MemfdFlags, Seals};

use super::{
    NOT_FOUND,
    list_object::{Machine, list_object},
};
use crate::{
    Kernel,
    kept::Kept,
    kernel::{Fcntl, Leaked},
    linux::loader as raw,
};

/// A set the process holds open: the members and flags it was asked for with, and its token.
struct OpenSet {
    members: Box<[CString]>,
    flags: c_int,
    set: Library,
}

impl OpenSet {
    /// Whether this is the set of `members`, in that order, opened with `flags`.
    fn is(&self, members: &[&CStr], flags: c_int) -> bool {
        self.flags == flags && self.members.len() == members.len() && self.members.iter().zip(members).all(|(kept, asked)| kept.as_c_str() == *asked)
    }
}

/// Every set the process has opened. A set is never closed, so the list only grows, by one entry
/// per distinct list of members, and a list asked for again is answered from here: its memory
/// file is made once.
///
/// It takes no lock, as the loader's other state takes none: a child forked while another thread
/// was opening a set finds the list whole, and the sets in it open, since a forked child keeps
/// the parent's descriptors and mappings.
static SETS: Kept<OpenSet> = Kept::new();

/// The failure of a set that names none of its members: `NotLoaded` of the first, or of no name
/// for a set with no member.
fn not_loaded(members: &[&CStr], why: &dyn Fn(&str) -> String) -> LoadFailure {
    let first = members.first().copied().unwrap_or(c"");
    LoadFailure::NotLoaded {
        soname: first.to_owned(),
        reason: why(&first.to_string_lossy()),
    }
}

/// The failure a refused `open_set(members)` answers, as a refused `open` of its first member
/// would: a file found nowhere for `ENOENT`, one that did not load for any other error.
pub(super) fn refusal(members: &[&CStr], e: &io::Error) -> LoadFailure {
    let failure = not_loaded(members, &|first| format!("{first}: cannot open shared object file: {e}"));
    match failure {
        LoadFailure::NotLoaded { soname, reason } if e.raw_os_error() == Some(libc::ENOENT) => LoadFailure::Absent { soname, reason },
        failure => failure,
    }
}

/// Sorts the dynamic linker's `reason` for refusing the list object at `list`, which needs
/// `members`.
///
/// The text begins with the file that failed. [`LoadFailure::Absent`] of a member when that file
/// is the member, found nowhere; [`LoadFailure::NotLoaded`] of the first member for any other
/// text: an undefined symbol, a member's own dependency found nowhere, or the list object itself
/// not found, which is `/proc` not mounted.
///
/// The text is glibc's in the C locale, as [`super::failure`]'s is: translated, a missing member
/// reads as `NotLoaded`.
fn failure(members: &[&CStr], list: &CStr, reason: String) -> LoadFailure {
    let missing = reason.strip_suffix(NOT_FOUND);
    if let Some(member) = missing.and_then(|file| members.iter().find(|member| member.to_string_lossy() == file)) {
        return LoadFailure::Absent { soname: (*member).to_owned(), reason };
    }
    if missing.is_some_and(|file| file == list.to_string_lossy()) {
        return not_loaded(members, &|first| {
            format!("{first}: the set's list object could not be opened ({reason}): the dynamic linker reads it through /proc, which must be mounted")
        });
    }
    not_loaded(members, &|_| reason.clone())
}

/// Makes the memory file that holds `bytes`, sealed against any change: the descriptor, and the
/// step that failed otherwise (`memfd_create`, `write`, `fcntl`).
///
/// The file is close-on-exec and never executable (`MFD_NOEXEC_SEAL`, which the kernel's
/// `vm.memfd_noexec` settings 1 and 2 require of every memory file), and its seals keep the
/// bytes the linker maps the ones written here.
fn sealed_file<K: Kernel>(kernel: &K, bytes: &[u8]) -> Result<OwnedFd, (&'static str, io::Error)> {
    let fd = kernel
        .memfd_create(c"worldports-library-set", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING | MemfdFlags::NOEXEC_SEAL)
        .map_err(|e| ("memfd_create", e))?;
    let written = (|| {
        let mut rest = bytes;
        while !rest.is_empty() {
            match kernel.write(fd.as_fd(), rest).map_err(|e| ("write", e))? {
                0 => return Err(("write", io::Error::from(io::ErrorKind::WriteZero))),
                n => rest = &rest[n.min(rest.len())..],
            }
        }
        let seals = Seals::SEAL | Seals::SHRINK | Seals::GROW | Seals::WRITE;
        kernel.fcntl(fd.as_fd(), Fcntl::AddSeals(seals)).map(drop).map_err(|e| ("fcntl", e))
    })();
    match written {
        Ok(()) => Ok(fd),
        Err(failed) => {
            // The step's own error is the answer; the close releases the descriptor whatever it answers.
            let _ = kernel.close(fd);
            Err(failed)
        }
    }
}

/// Opens `members` as one set with `dlopen`'s `flags`, or answers the set already open for the
/// same list and flags.
///
/// The memory file's descriptor is kept open for the rest of the process, and `kernel` is told
/// of it as a resource kept ([`Leaked::Fd`]). The linker knows a loaded object by the path it
/// was opened by, here `/proc/self/fd/<n>`: were the descriptor closed, the next set's file
/// would take its number, and the linker would answer the earlier set for it, loading nothing.
/// A set that fails to load leaves no object, so its descriptor is closed.
///
/// # Safety
///
/// As [`Loader::open_set`](worldports::Loader::open_set)'s.
pub(super) unsafe fn open<K: Kernel>(kernel: &K, members: &[&CStr], flags: c_int) -> Result<Library, LoadFailure> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if members.is_empty() {
        return Err(not_loaded(members, &|_| String::from("a library set has no member")));
    }
    if let Some(open) = SETS.find(|open| open.is(members, flags)) {
        return Ok(open.set);
    }
    // Relaxed: the counter orders nothing but itself; it only makes each object's name its own.
    let soname = CString::new(format!("worldports-library-set-{}", NEXT.fetch_add(1, Ordering::Relaxed))).unwrap_or_else(|_| unreachable!("a number holds no NUL"));
    let fd = sealed_file(kernel, &list_object(Machine::HOST, &soname, members))
        .map_err(|(step, e)| not_loaded(members, &|first| format!("{first}: the set's list object could not be made in a memory file ({step}): {e}")))?;
    let path = CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap_or_else(|_| unreachable!("a number holds no NUL"));
    // SAFETY: what loading the members runs is this fn's caller's to vouch for (`# Safety`); the
    // list object itself holds no code and no initialiser.
    match unsafe { raw::dlopen(Some(&path), flags) } {
        Ok(handle) => {
            kernel.leak(Leaked::Fd(fd.as_fd()));
            // Kept open for the rest of the process: see this fn's doc.
            let _ = fd.into_raw_fd();
            let opened = OpenSet {
                members: members.iter().map(|member| (*member).to_owned()).collect(),
                flags,
                set: super::library(handle),
            };
            // Another thread may have opened the same list meanwhile: both objects stay loaded,
            // each with its descriptor, and every caller is answered the first one kept.
            Ok(SETS.find_or_add(|open| open.is(members, flags), || opened).set)
        }
        Err(reason) => {
            // The load's failure is the answer; the close releases the descriptor whatever it answers.
            let _ = kernel.close(fd);
            Err(failure(members, &path, reason))
        }
    }
}

#[cfg(test)]
mod tests {
    use core::ffi::CStr;
    use std::{ffi::CString, format, io};

    use worldports::LoadFailure;

    use super::{failure, refusal};

    const MEMBERS: [&CStr; 3] = [c"libblock_env.so.4", c"libblock_nvme.so.4", c"libcrypto.so.3"];
    const LIST: &CStr = c"/proc/self/fd/3";

    fn named(failure: &LoadFailure) -> (&CStr, &str, bool) {
        match failure {
            LoadFailure::Absent { soname, reason } => (soname, reason, true),
            LoadFailure::NotLoaded { soname, reason } => (soname, reason, false),
            other => panic!("a failure this crate does not make: {other:?}"),
        }
    }

    #[test]
    fn a_member_found_nowhere_is_absent_and_named() {
        let text = "libblock_nvme.so.4: cannot open shared object file: No such file or directory";
        let missing = failure(&MEMBERS, LIST, text.into());
        assert_eq!(named(&missing), (MEMBERS[1], text, true));
        assert_eq!(missing.to_string(), text, "the linker's text is shown alone");
    }

    #[test]
    fn a_member_given_as_a_path_is_named_as_it_was_given() {
        let members = [c"/opt/block/libblock_env.so.4", c"./libblock_nvme.so.4"];
        let text = "./libblock_nvme.so.4: cannot open shared object file: No such file or directory";
        assert_eq!(named(&failure(&members, LIST, text.into())), (members[1], text, true));
    }

    #[test]
    fn any_other_text_is_not_loaded_and_names_the_first_member() {
        for text in [
            "/usr/lib/libblock_util.so.4: undefined symbol: crc16_t10dif_copy",
            // A member's own dependency: no member of the list.
            "libisal.so.2: cannot open shared object file: No such file or directory",
            // A member that was found: another reason than "No such file".
            "libblock_nvme.so.4: cannot open shared object file: Permission denied",
            "libblock_nvme.so.4: wrong ELF class: ELFCLASS32",
            // A name that only begins as a member's does.
            "libcrypto.so.30: cannot open shared object file: No such file or directory",
            "unknown dynamic-linker error",
            "",
        ] {
            assert_eq!(named(&failure(&MEMBERS, LIST, text.into())), (MEMBERS[0], text, false), "{text:?}");
        }
    }

    #[test]
    fn a_list_object_found_nowhere_says_that_proc_is_needed() {
        let text = "/proc/self/fd/3: cannot open shared object file: No such file or directory";
        let unmounted = failure(&MEMBERS, LIST, text.into());
        let (soname, reason, absent) = named(&unmounted);
        assert_eq!((soname, absent), (MEMBERS[0], false));
        assert_eq!(
            reason,
            format!("libblock_env.so.4: the set's list object could not be opened ({text}): the dynamic linker reads it through /proc, which must be mounted")
        );
    }

    #[test]
    fn a_refused_set_answers_as_a_refused_open_of_its_first_member() {
        for (code, is_absent) in [(libc::ENOENT, true), (libc::EACCES, false), (libc::EMFILE, false)] {
            let error = io::Error::from_raw_os_error(code);
            let refused = refusal(&MEMBERS, &error);
            let text = format!("libblock_env.so.4: cannot open shared object file: {error}");
            assert_eq!(named(&refused), (MEMBERS[0], text.as_str(), is_absent));
        }
        let empty = refusal(&[], &io::Error::from_raw_os_error(libc::ENOMEM));
        assert_eq!(named(&empty).0, CString::default().as_c_str());
    }
}
