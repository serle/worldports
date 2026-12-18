//! Every call of the files part, each made once at a site.

use std::{
    io::{IoSlice, IoSliceMut},
    os::unix::fs::symlink,
};

use worldports::{
    FallocateFlags, FileHandle, FileTimes, FlockOp, OfdLock, OpenOptions, RenameFlags, RwFlags, StatFlags, StatxMask, SyncRangeFlags, UnlinkFlags, World, XattrFlags, conformance::Breach, fs_calls,
    prelude::*,
};

use super::{Lines, told};
use crate::{fs_storage::no_key, scratch};

/// Makes every call of the files part; its answer is the lines they were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn files<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let dir = scratch(w, "told");
    let rw = *OpenOptions::new().read(true).write(true).create(true);
    let (close, kept) = (dir.join("spx.close"), dir.join("spx.kept"));

    told!(lines, w, fs_calls::CreateDirAll, create_dir_all(&dir)).expect("mkdir");
    told!(lines, w, fs_calls::Write, write(&close, "5912.25")).expect("write");
    let _ = told!(lines, w, fs_calls::Read, read(&close));
    let _ = told!(lines, w, fs_calls::ReadToString, read_to_string(&close));
    let _ = told!(lines, w, fs_calls::ReadDir, read_dir(&dir));
    let _ = told!(lines, w, fs_calls::Metadata, metadata(&close));
    let _ = told!(lines, w, fs_calls::Statfs, statfs(&dir));
    let _ = told!(lines, w, fs_calls::Rename, rename(&close, &kept));
    let _ = told!(lines, w, fs_calls::HardLink, hard_link(&kept, &close));
    let _ = told!(lines, w, fs_calls::SymlinkMetadata, symlink_metadata(&kept));
    symlink("spx.kept", dir.join("alias")).expect("symlink");
    let _ = told!(lines, w, fs_calls::ReadLink, read_link(dir.join("alias")));
    let _ = told!(lines, w, fs_calls::RemoveFile, remove_file(&kept));

    let f = told!(lines, w, fs_calls::Open, open(&close, &rw)).expect("open");
    let d = told!(lines, w, fs_calls::OpenDir, open_dir(&dir)).expect("open_dir");
    let _ = told!(lines, w, fs_calls::OpenAt, open_at(&d, "spx.close", &rw));
    // Refused by the kernel (the name is taken), and told all the same.
    let _ = told!(lines, w, fs_calls::LinkAt, link_at(&f, &d, "spx.close"));
    let _ = told!(lines, w, fs_calls::StatAt, stat_at(&d, "spx.close", StatFlags::empty()));
    let _ = told!(lines, w, fs_calls::UnlinkAt, unlink_at(&d, "alias", UnlinkFlags::empty()));
    let _ = told!(lines, w, fs_calls::RenameAt, rename_at(&d, "spx.close", &d, "spx.kept", RenameFlags::empty()));

    let _ = told!(lines, w, fs_calls::WriteAt, write_at(&f, b"5913", 0));
    let _ = told!(lines, w, fs_calls::ReadAt, read_at(&f, &mut [0; 4], 0));
    let _ = told!(lines, w, fs_calls::WriteAtWith, write_at_with(&f, &[IoSlice::new(b"5914")], 0, RwFlags::empty()));
    let _ = told!(lines, w, fs_calls::ReadAtWith, read_at_with(&f, &mut [IoSliceMut::new(&mut [0; 4])], 0, RwFlags::empty()));
    let _ = told!(lines, w, fs_calls::SetLen, set_len(&f, 4096));
    let _ = told!(lines, w, fs_calls::Fallocate, fallocate(&f, FallocateFlags::KEEP_SIZE, 0, 4096));
    let _ = told!(lines, w, fs_calls::SetTimes, set_times(&f, FileTimes::default()));
    let _ = told!(lines, w, fs_calls::SyncFileRange, sync_file_range(&f, 0, 4096, SyncRangeFlags::WRITE));
    let _ = told!(lines, w, fs_calls::SyncData, sync_data(&f));
    let _ = told!(lines, w, fs_calls::SyncAll, sync_all(&f));
    let _ = told!(lines, w, fs_calls::Fstat, fstat(&f));
    let _ = told!(lines, w, fs_calls::Fstatfs, fstatfs(&f));
    let _ = told!(lines, w, fs_calls::Statx, statx(&f, StatxMask::INO));
    let _ = told!(lines, w, fs_calls::FileFlags, file_flags(&f));
    let _ = told!(lines, w, fs_calls::EncryptionPolicy, encryption_policy(&f));
    let _ = told!(lines, w, fs_calls::EncryptionKeyStatus, encryption_key_status(&f, &no_key()));

    let _ = told!(lines, w, fs_calls::XattrSet, xattr_set(&f, c"user.worldports", b"1", XattrFlags::CREATE));
    let _ = told!(lines, w, fs_calls::XattrGet, xattr_get(&f, c"user.worldports", &mut [0; 4]));
    let _ = told!(lines, w, fs_calls::Flock, flock(&f, FlockOp::EXCLUSIVE | FlockOp::NONBLOCK));
    let _ = told!(lines, w, fs_calls::OfdLock, ofd_lock(&f, &OfdLock::write(0, 4)));
    let _ = told!(lines, w, fs_calls::OfdQuery, ofd_query(&f, &OfdLock::read(0, 4)));
    let _ = told!(lines, w, fs_calls::OpenByHandleAt, open_by_handle_at(&d, &FileHandle::new(0, vec![0; 8]), &rw));

    told!(lines, w, fs_calls::RemoveDir, remove_dir(dir.join("none"))).expect_err("no such directory");
    Ok(lines.text())
}
