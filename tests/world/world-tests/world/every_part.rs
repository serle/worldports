//! Conformance of every part, on every world, the outside bench included: a file made durable
//! with its directory, a memfd sized through the files part, anonymous memory written and
//! unmapped, and a shared region made, opened and removed.
//!
//! Doors: `fs.open`, `fs.open_dir`, `fs.sync_all`, `fs.fstat`, `fs.set_len` (on the system calls'
//! memfd), `os.memfd_create`, `os.mmap_anon`, `os.munmap`, `shm.create`, `shm.open`, `shm.unlink`,
//! and a labelled call through the world's site hooks.

use std::{
    io::Write,
    process,
    sync::atomic::{AtomicU32, Ordering},
};

use worldports::{FileKind, MapFlags, MemfdFlags, OpenOptions, PageSize, Point, Prot, Site, fs_calls, prelude::*};

use outside::Bench;
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted, scratch, shape};

/// A file written, made durable with its directory, and read back by its descriptor.
fn a_durable_file<W: World>(w: &W) -> Vec<String> {
    let fs = w.fs();
    let dir = scratch(w, "durable");
    fs.create_dir_all(&dir).expect("mkdir");
    let file = fs.open(dir.join("spx.last"), OpenOptions::new().read(true).write(true).create(true)).expect("open");
    fs.writer(&file).write_all(b"6050.25").expect("write");
    let d = fs.open_dir(&dir).expect("open_dir");
    vec![
        format!("sync file {}", shape(&fs.sync_all(&file))),
        format!("sync dir {}", shape(&fs.sync_all(&d))),
        format!("fstat file {:?}", fs.fstat(&file).map(|m| (m.len, m.kind))),
        format!("fstat dir {:?}", fs.fstat(&d).map(|m| m.kind == FileKind::Dir)),
    ]
}

/// A memfd the system calls make, sized and read through the files part: a resource crossing
/// from one part to another.
fn a_memfd_through_the_files<W: World>(w: &W) -> Vec<String> {
    let memfd = w.os().memfd_create(c"spx-book", MemfdFlags::CLOEXEC).expect("memfd_create");
    vec![
        format!("set_len {}", shape(&w.fs().set_len(&memfd, 4096))),
        format!("fstat {:?}", w.fs().fstat(&memfd).map(|m| (m.len, m.kind))),
    ]
}

/// Anonymous memory mapped, written through its pointer, read back, and unmapped whole.
fn anonymous_memory<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let map = os.mmap_anon(4096, Prot::READ_WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let byte = map.as_ptr().wrapping_add(100);
    // SAFETY: `byte` is inside a writable mapping of 4096 bytes, live until `munmap` below, and
    // no reference into it exists.
    unsafe { byte.write(7) };
    // SAFETY: as above; the byte was just written.
    let read = unsafe { byte.read() };
    vec![
        format!("len {}", map.len()),
        format!("read {read}"),
        format!("munmap {}", shape(&os.munmap(map, 0..4096).map_err(|e| e.error))),
    ]
}

/// A region made, made again (`EEXIST`), opened by name, unlinked, and gone.
fn a_region<W: World>(w: &W) -> Vec<String> {
    let shm = w.shm();
    // One name per call: tests sharing a process (plain `cargo test`) must not meet each other's.
    static CALL: AtomicU32 = AtomicU32::new(0);
    let name = format!("worldports-every-{}-{}", process::id(), CALL.fetch_add(1, Ordering::Relaxed));
    let r = shm.create(&name, 4096, PageSize::Base);
    let out = vec![
        format!("create {}", shape(&r)),
        format!("again {}", shape(&shm.create(&name, 4096, PageSize::Base))),
        format!("open {:?}", shm.open(&name).map(|o| o.len())),
        format!("unlink {}", shape(&shm.unlink(&name))),
        format!("gone {}", shape(&shm.open(&name))),
    ];
    drop(r);
    // A world that refuses the unlink above must not leave the name on the machine.
    let _ = Host.shm().unlink(&name);
    out
}

/// Each case's answers, on one world.
pub(crate) fn every_part<W: World>(w: &W) -> Vec<String> {
    [a_durable_file(w), a_memfd_through_the_files(w), anonymous_memory(w), a_region(w)].concat()
}

#[test]
#[cfg_attr(miri, ignore = "the host's calls are foreign calls Miri cannot make")]
fn every_part_answers_alike_on_every_world() {
    let host = every_part(&Host);
    assert_eq!(host[2], "fstat file Ok((7, File))");
    alike(&host, &every_part(&parts! {}));
    alike(&host, &every_part(&counted()));
    alike(&host, &every_part(&Bench::new()));
}

/// Doors: `World::at`, `World::enter_site`, `World::leave_site`, `World::reach_point`.
#[test]
fn a_labelled_call_reaches_the_worlds_hooks_around_the_parts_call() {
    let w = Bench::new();
    let save: Site<fs_calls::Write> = Site::__new("quotes.save");
    let published: Site<Point> = Site::__new("quotes.published");
    w.at(save).write("/spx.last", "6050.25").expect("in memory");
    w.at(published).reach();
    assert_eq!(w.fs().read_to_string("/spx.last").expect("in memory"), "6050.25");
    assert_eq!(w.journal(), ["enter quotes.save fs.write", "leave", "reach quotes.published"]);
    // On `Host` the hooks do nothing and the view is the call.
    let dir = scratch(&Host, "labelled");
    Host.fs().create_dir_all(&dir).expect("mkdir");
    Host.at(save).write(dir.join("spx.last"), "6050.25").expect("write");
    assert_eq!(Host.fs().read_to_string(dir.join("spx.last")).expect("read"), "6050.25");
}
