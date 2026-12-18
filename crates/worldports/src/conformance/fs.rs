//! The files' cases: a round trip, missing paths, a listing, renames, text, and positional
//! writes from two threads.

use std::{
    format,
    io::{ErrorKind, Read as _},
    ops::Deref,
    path::{Path, PathBuf},
    sync::Arc,
    vec::Vec,
};

use super::{
    Breach,
    case::{Case, SOON},
};
use crate::{Clock, DirEntry, Env, FileKind, Fs, OpenOptions, Random, RenameFlags, Threads, World};

/// A directory under the world's temporary directory that no other case uses, removed with what
/// the case left in it when the case ends.
pub(super) struct Scratch<'w, W: World> {
    w: &'w W,
    path: PathBuf,
}

impl<'w, W: World> Scratch<'w, W> {
    /// Makes the directory.
    pub(super) fn new<C: Clock>(w: &'w W, case: &Case<C>) -> Result<Self, Breach> {
        let n = case.setup("random.next_u64", w.random().next_u64())?;
        let path = w.env().temp_dir().join(format!("worldports-conformance-{n:016x}"));
        case.setup("fs.create_dir_all", w.fs().create_dir_all(&path))?;
        Ok(Self { w, path })
    }
}

impl<W: World> Deref for Scratch<'_, W> {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl<W: World> Drop for Scratch<'_, W> {
    fn drop(&mut self) {
        let fs = self.w.fs();
        // A case that failed leaves what it made: each is removed if it can be, and a failure
        // here is no breach.
        for e in fs.read_dir(&self.path).unwrap_or_default() {
            let at = self.path.join(&e.name);
            let _ = if e.kind == FileKind::Dir { fs.remove_dir(&at) } else { fs.remove_file(&at) };
        }
        let _ = fs.remove_dir(&self.path);
    }
}

/// Checks a whole-file round trip: bytes and text read back as written, a write replaces the whole
/// file, and a file and its directory have their kinds and two ids.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn fs_round_trip<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("fs_round_trip", w.clock());
    let (dir, fs) = (Scratch::new(w, &case)?, w.fs());
    let quote = dir.join("spx.last");
    let text = "2026-12-09T14:30:00Z 6050.25 6050.50\n";
    case.setup("fs.write", fs.write(&quote, text))?;
    let bytes = case.setup("fs.read", fs.read(&quote))?;
    case.ensure(bytes == text.as_bytes(), "fs.read", || format!("answered {bytes:?}, not the bytes written"))?;
    let back = case.setup("fs.read_to_string", fs.read_to_string(&quote))?;
    case.ensure(back == text, "fs.read_to_string", || format!("answered {back:?}, not the text written"))?;
    case.setup("fs.write", fs.write(&quote, "short"))?;
    let meta = case.setup("fs.metadata", fs.metadata(&quote))?;
    case.ensure((meta.len, meta.kind) == (5, FileKind::File), "fs.write", || {
        format!("left a {:?} of {} bytes after writing 5", meta.kind, meta.len)
    })?;
    let d = case.setup("fs.metadata", fs.metadata(&*dir))?;
    case.ensure(d.kind == FileKind::Dir, "fs.metadata", || format!("answered {:?} for a directory", d.kind))?;
    case.ensure(d.id != meta.id, "fs.metadata", || format!("answered one id, {:?}, for a file and its directory", d.id))?;
    let raw = dir.join("raw");
    case.setup("fs.write", fs.write(&raw, [0xff, 0xfe]))?;
    let text = case.served("fs.read_to_string", fs.read_to_string(&raw))?.map_err(|e| e.kind());
    case.ensure(text == Err(ErrorKind::InvalidData), "fs.read_to_string", || {
        format!("answered {text:?} for bytes that are not UTF-8, not `InvalidData`")
    })
}

/// Checks that each call on a missing path answers `NotFound`, and that a write does not create
/// its directory.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn fs_missing_is_not_found<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("fs_missing_is_not_found", w.clock());
    let (dir, fs) = (Scratch::new(w, &case)?, w.fs());
    let (gone, nowhere) = (dir.join("spx.last"), dir.join("nowhere"));
    let answers = [
        ("fs.read", fs.read(&gone).map(drop)),
        ("fs.metadata", fs.metadata(&gone).map(drop)),
        ("fs.remove_file", fs.remove_file(&gone)),
        ("fs.read_dir", fs.read_dir(&nowhere).map(drop)),
        ("fs.write", fs.write(nowhere.join("spx.last"), "x")),
    ];
    for (call, answer) in answers {
        let kind = case.served(call, answer)?.map_err(|e| e.kind());
        case.ensure(kind == Err(ErrorKind::NotFound), call, || format!("answered {kind:?} for a missing path, not `NotFound`"))?;
    }
    Ok(())
}

/// Checks a listing and a rename: each entry is listed once with its kind, and a rename moves a
/// file over another.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn fs_rename<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("fs_rename", w.clock());
    let (dir, fs) = (Scratch::new(w, &case)?, w.fs());
    case.setup("fs.create_dir_all", fs.create_dir_all(dir.join("archive")))?;
    let (next, last) = (dir.join("spx.next"), dir.join("spx.last"));
    case.setup("fs.write", fs.write(&last, "old"))?;
    let mut entries = case.setup("fs.read_dir", fs.read_dir(&*dir))?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let want = [DirEntry::new("archive", FileKind::Dir), DirEntry::new("spx.last", FileKind::File)];
    case.ensure(entries == want, "fs.read_dir", || format!("listed {entries:?}, not {want:?}"))?;
    case.setup("fs.write", fs.write(&next, "new"))?;
    case.setup("fs.rename", fs.rename(&next, &last))?;
    let moved = case.setup("fs.read_to_string", fs.read_to_string(&last))?;
    case.ensure(moved == "new", "fs.rename", || format!("left {moved:?} at the target, not the moved file's text"))?;
    let gone = case.served("fs.metadata", fs.metadata(&next))?.map(drop).map_err(|e| e.kind());
    case.ensure(gone == Err(ErrorKind::NotFound), "fs.rename", || format!("left the source: `metadata` answers {gone:?}"))
}

/// Checks that a `NOREPLACE` rename onto an existing name answers `AlreadyExists` and leaves both
/// files.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn rename_noreplace<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("rename_noreplace", w.clock());
    let (dir, fs) = (Scratch::new(w, &case)?, w.fs());
    let (next, last) = (dir.join("spx.next"), dir.join("spx.last"));
    case.setup("fs.write", fs.write(&last, "old"))?;
    case.setup("fs.write", fs.write(&next, "new"))?;
    let d = case.setup("fs.open_dir", fs.open_dir(&*dir))?;
    let refused = case.served("fs.rename_at", fs.rename_at(&d, "spx.next", &d, "spx.last", RenameFlags::NOREPLACE))?.map_err(|e| e.kind());
    case.ensure(refused == Err(ErrorKind::AlreadyExists), "fs.rename_at", || {
        format!("answered {refused:?} for `NOREPLACE` onto an existing name")
    })?;
    let kept = (
        case.served("fs.read_to_string", fs.read_to_string(&last))?.ok(),
        case.served("fs.read_to_string", fs.read_to_string(&next))?.ok(),
    );
    case.ensure(kept.0.as_deref() == Some("old") && kept.1.as_deref() == Some("new"), "fs.rename_at", || {
        format!("left {kept:?}, not both files")
    })
}

/// Checks positional calls through one handle: two world threads write disjoint ranges, both
/// land, and the handle's cursor stays at the start.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn positional_shared<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("positional_shared", w.clock());
    let (dir, fs) = (Scratch::new(w, &case)?, w.fs());
    let file = case.setup("fs.open", fs.open(dir.join("book"), OpenOptions::new().read(true).write(true).create(true)))?;
    let file = Arc::new(file);
    let mut writers = Vec::new();
    for half in 0..2u8 {
        let (theirs, f) = (w.clone(), Arc::clone(&file));
        let h = w
            .threads()
            .spawn("case-positional", move || theirs.fs().write_at(&f, &[b'a' + half; 4], u64::from(half) * 4).map_err(|e| e.kind()));
        writers.push(case.setup("threads.spawn", h)?);
    }
    for mut h in writers {
        let joined = case.served("threads.join_by", w.threads().join_by(&mut h, case.after(SOON)))?;
        if matches!(joined, Ok(Some(Ok(Err(ErrorKind::Unsupported))))) {
            return Err(case.unserved("fs.write_at"));
        }
        case.ensure(matches!(joined, Ok(Some(Ok(Ok(4))))), "fs.write_at", || format!("a writer answered {joined:?}, not 4 bytes"))?;
    }
    let mut back = [0u8; 8];
    let read = case.served("fs.read_at", fs.read_at(&file, &mut back, 0))?;
    case.ensure(matches!(read, Ok(8)) && &back == b"aaaabbbb", "fs.read_at", || {
        format!("answered {read:?} and {back:?}, not both halves")
    })?;
    let mut cursor = Vec::new();
    case.setup("fs.reader", fs.reader(&file).read_to_end(&mut cursor))?;
    case.ensure(cursor == b"aaaabbbb", "fs.write_at", || format!("moved the handle's cursor: a read from it answers {cursor:?}"))
}
