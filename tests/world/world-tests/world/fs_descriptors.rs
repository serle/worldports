//! Conformance of the directory, descriptor and lock calls of `Fs`, on `Host` and on `parts! {}`.

use std::{
    env,
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::symlink,
    path::Path,
    process, str,
};

use libc::O_TMPFILE;
use worldports::{FallocateFlags, FlockOp, OfdLock, OpenOptions, StatFlags, StatxMask, UnlinkFlags, XattrFlags, prelude::*};
use worldports_host::{Host, parts};

use crate::alike;

/// A block store's naming sequence, through whichever world: an unnamed file in a directory, sized,
/// allocated, locked, given a name, made durable with the directory, read back by name.
fn names_a_block<W: World>(w: &W, dir: &Path) -> Vec<String> {
    let fs = w.fs();
    fs.create_dir_all(dir).expect("mkdir");
    let d = fs.open_dir(dir).expect("open_dir");
    let tmp = fs.open(dir, OpenOptions::new().read(true).write(true).custom_flags(O_TMPFILE)).expect("an O_TMPFILE file");
    fs.writer(&tmp).write_all(b"slot").expect("write");
    fs.set_len(&tmp, 8192).expect("set_len");
    fs.fallocate(&tmp, FallocateFlags::KEEP_SIZE, 0, 4096).expect("fallocate");
    fs.flock(&tmp, FlockOp::EXCLUSIVE | FlockOp::NONBLOCK).expect("flock");
    fs.ofd_lock(&tmp, &OfdLock::write(0, 4096)).expect("ofd_lock");
    let free = fs.ofd_query(&tmp, &OfdLock::read(0, 10)).expect("ofd_query");
    fs.link_at(&tmp, &d, "block-0").expect("link_at");
    fs.sync_all(&d).expect("a directory's fsync");
    fs.sync_data(&tmp).expect("fdatasync");
    let mut out = vec![];
    out.push(format!("fstat {:?}", fs.fstat(&tmp).map(|m| m.len)));
    out.push(format!("stat_at {:?}", fs.stat_at(&d, "block-0", StatFlags::empty()).map(|m| m.len)));
    out.push(format!("own lock {:?}", free.kind));
    let again = fs.open_at(&d, "block-0", OpenOptions::new().read(true)).expect("open_at");
    let mut head = [0u8; 4];
    let mut reader = fs.reader(&again);
    reader.seek(SeekFrom::Start(0)).expect("seek");
    reader.read_exact(&mut head).expect("read");
    out.push(format!("read back {:?}", str::from_utf8(&head)));
    // One file's identity three ways: by its name, by its descriptor, by `statx`'s device pair.
    let named = fs.stat_at(&d, "block-0", StatFlags::empty()).expect("stat_at").id;
    let held = fs.fstat(&again).expect("fstat").id;
    let packed = fs.statx(&again, StatxMask::INO).expect("statx").id();
    let other = fs.fstat(&d).expect("the directory's fstat").id;
    out.push(format!(
        "one file by name, descriptor and statx {}, the directory another {}",
        named == held && held == packed,
        other != named
    ));
    let attr = fs.xattr_set(&again, c"user.worldports", b"1", XattrFlags::CREATE);
    if attr.is_ok() {
        let mut v = [0u8; 4];
        out.push(format!("xattr {:?}", fs.xattr_get(&again, c"user.worldports", &mut v)));
    }
    fs.hard_link(dir.join("block-0"), dir.join("block-1")).expect("hard_link");
    symlink("block-1", fs.real_path(dir.join("alias")).expect("a world on the real files")).expect("symlink");
    out.push(format!("read_link {:?}", fs.read_link(dir.join("alias"))));
    out.push(format!("symlink_metadata {:?}", fs.symlink_metadata(dir.join("alias")).map(|m| m.kind)));
    fs.unlink_at(&d, "alias", UnlinkFlags::empty()).expect("unlink alias");
    fs.unlink_at(&d, "block-1", UnlinkFlags::empty()).expect("unlink");
    fs.unlink_at(&d, "block-0", UnlinkFlags::empty()).expect("unlink");
    fs.create_dir_all(dir.join("sub")).expect("mkdir sub");
    fs.unlink_at(&d, "sub", UnlinkFlags::REMOVE_DIR).expect("rmdir");
    drop(d);
    fs.remove_dir(dir).expect("remove_dir");
    out
}

/// Doors: `fs.create_dir_all`, `fs.open_dir`, `fs.open`, `fs.set_len`, `fs.fallocate`, `fs.flock`, `fs.ofd_lock`, `fs.ofd_query`, `fs.link_at`, `fs.sync_all`, `fs.sync_data`, `fs.fstat`, `fs.stat_at`, `fs.statx`, `fs.open_at`, `fs.xattr_set`, `fs.xattr_get`, `fs.hard_link`, `fs.read_link`, `fs.symlink_metadata`, `fs.unlink_at`, `fs.remove_dir`, `fs.real_path`.
#[test]
fn the_descriptor_calls_answer_alike() {
    let base = env::temp_dir().join(format!("worldports-fs-{}", process::id()));
    let host = names_a_block(&Host, &base);
    alike(&host, &names_a_block(&parts! {}, &base));
    assert_eq!(host[0], "fstat Ok(8192)");
    assert_eq!(host[3], "read back Ok(\"slot\")");
    assert_eq!(host[4], "one file by name, descriptor and statx true, the directory another true");
}
