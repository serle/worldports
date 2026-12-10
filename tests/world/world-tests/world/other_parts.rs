//! Conformance of the remaining parts: the files part's path calls, the shared regions, the
//! environment and the loader, compared by what holds on every machine: an unset name, an absent
//! library, an address no library maps.

use std::{env, path::Path, process, ptr::NonNull};

use outside::Bench;
use worldports::{LoadFailure, LoadFlags, OpenOptions, PageSize, StatxMask, World, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, shape};

/// The path calls over a directory `d`: write, read back three ways, list, stat, rename and
/// remove, and the filesystem calls' answers' presence.
fn paths<W: World>(w: &W, d: &Path) -> Vec<String> {
    let fs = w.fs();
    fs.create_dir_all(d).expect("mkdir");
    let a = d.join("a");
    let mut out = vec![format!("write {}", shape(&fs.write(&a, "hello")))];
    out.push(format!("read {:?}", fs.read(&a)));
    out.push(format!("read_to_string {:?}", fs.read_to_string(&a)));
    out.push(format!("read_dir {:?}", fs.read_dir(d).map(|v| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>())));
    out.push(format!("metadata {:?}", fs.metadata(&a).map(|m| m.len)));
    out.push(format!("statfs {}", shape(&fs.statfs(&a))));
    let f = fs.open(&a, OpenOptions::new().read(true)).expect("open");
    out.push(format!("fstatfs {}", shape(&fs.fstatfs(&f))));
    out.push(format!("statx {:?}", fs.statx(&f, StatxMask::SIZE).map(|x| x.size)));
    drop(f);
    let b = d.join("b");
    out.push(format!("rename {}", shape(&fs.rename(&a, &b))));
    out.push(format!("old name {}", shape(&fs.metadata(&a))));
    out.push(format!("remove_file {}", shape(&fs.remove_file(&b))));
    out.push(format!("again {}", shape(&fs.remove_file(&b))));
    fs.remove_dir(d).expect("rmdir");
    out
}

/// Doors: `fs.write`, `fs.read`, `fs.read_to_string`, `fs.read_dir`, `fs.metadata`, `fs.statfs`, `fs.fstatfs`, `fs.statx`, `fs.rename`, `fs.remove_file`.
#[test]
#[cfg_attr(miri, ignore = "`statfs` and `statx` are foreign calls Miri cannot make")]
fn the_path_calls_answer_alike() {
    let dir = env::temp_dir().join(format!("worldports-parts-{}", process::id()));
    let host = paths(&Host, &dir);
    alike(&host, &paths(&parts! {}, &dir));
    assert_eq!(host[1], "read Ok([104, 101, 108, 108, 111])");
}

/// A region made, made again (`EEXIST`), opened by name, unlinked, and gone.
fn regions<W: World>(w: &W, name: &str) -> Vec<String> {
    let shm = w.shm();
    let r = shm.create(name, 4096, PageSize::Base);
    let mut out = vec![format!("create {}", shape(&r))];
    out.push(format!("again {}", shape(&shm.create(name, 4096, PageSize::Base))));
    out.push(format!("open {:?}", shm.open(name).map(|o| o.len())));
    out.push(format!("unlink {}", shape(&shm.unlink(name))));
    out.push(format!("gone {}", shape(&shm.open(name))));
    drop(r);
    out
}

/// Doors: `shm.create`, `shm.open`, `shm.unlink`.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support file-backed memory mappings")]
fn the_shared_regions_answer_alike() {
    let name = format!("worldports-parts-{}", process::id());
    alike(&regions(&Host, &name), &regions(&parts! {}, &name));
    alike(&regions(&Host, &name), &regions(&Bench::new(), &name));
}

/// A variable nobody set, and the temporary directory's form.
fn environment<W: World>(w: &W) -> Vec<String> {
    let env = w.env();
    let key = "WORLDPORTS_PARTS_NEVER_SET";
    vec![
        format!("var {:?}", env.var(key)),
        format!("var_os {:?}", env.var_os(key)),
        format!("in vars {}", env.vars().iter().any(|(k, _)| k == key)),
        format!("temp_dir absolute {}", env.temp_dir().is_absolute()),
    ]
}

/// Doors: `env.var`, `env.var_os`, `env.vars`, `env.temp_dir`.
#[test]
fn the_environment_answers_alike() {
    alike(&environment(&Host), &environment(&parts! {}));
    alike(&environment(&Host), &environment(&Bench::new()));
}

/// A library nobody has, a symbol no object defines, and an address no library maps; the main
/// program's link-map name is empty, so it has no file name.
fn loading<W: World>(w: &W) -> Vec<String> {
    let l = w.loader();
    let heap = Box::new(0u64);
    let at = NonNull::from(&*heap).cast();
    let main = l.main_program();
    // SAFETY: no directory holds `libworldports-none.so.9`, so nothing is loaded and no
    // initialiser runs.
    let opened = unsafe { l.open(c"libworldports-none.so.9", LoadFlags::standard()) };
    vec![
        format!("in_process {:?}", l.in_process(c"libworldports-none.so.9").is_some()),
        format!("open absent {:?}", opened.err().map(|e| matches!(e, LoadFailure::Absent { .. }))),
        format!("symbol {:?}", l.symbol(main, c"worldports_parts_none")),
        format!("versioned {:?}", l.versioned_symbol(main, c"worldports_parts_none", c"CT_9")),
        format!("global {:?}", l.global_symbol(c"worldports_parts_none")),
        format!("global versioned {:?}", l.global_versioned_symbol(c"worldports_parts_none", c"CT_9")),
        format!("main file {:?}", l.file_of(l.object_of(main))),
        format!("object_at heap {:?}", l.object_at(at).is_some()),
        format!("undefined at heap {}", l.is_undefined_at(at)),
        format!("mapped_file_at heap {:?}", l.mapped_file_at(at)),
        format!("symbol_at heap {:?}", l.symbol_at(at)),
        format!("link_map starts at main {}", l.link_map().first() == Some(&l.object_of(main))),
    ]
}

/// Doors: `loader.in_process`, `loader.open`, `loader.main_program`, `loader.symbol`, `loader.versioned_symbol`, `loader.global_symbol`, `loader.global_versioned_symbol`, `loader.object_of`, `loader.file_of`, `loader.object_at`, `loader.is_undefined_at`, `loader.mapped_file_at`, `loader.symbol_at`, `loader.link_map`.
#[test]
#[cfg_attr(miri, ignore = "dlopen and dladdr are foreign calls Miri cannot make")]
fn the_loader_answers_alike() {
    alike(&loading(&Host), &loading(&parts! {}));
    alike(&loading(&Host), &loading(&Bench::new()));
}
