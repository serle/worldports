//! Conformance of the whole-file calls.
//!
//! Doors: `fs.read`, `fs.read_to_string`, `fs.write`, `fs.read_dir`, `fs.metadata`, `fs.create_dir_all`,
//! `fs.remove_file`, `fs.rename`.

use std::io::ErrorKind;

use worldports::{DirEntry, FileKind, Fs, World};

use crate::{on_every_world, scratch};

fn write_then_read_round_trips<W: World>(w: &W, world: &str) {
    let dir = scratch(w, "round-trip");
    let fs = w.fs();
    fs.create_dir_all(&dir).expect(world);
    let quote = dir.join("spx.last");
    fs.write(&quote, "2026-12-09T14:30:00Z 6050.25 6050.50\n").expect(world);
    assert_eq!(fs.read(&quote).expect(world), b"2026-12-09T14:30:00Z 6050.25 6050.50\n", "{world}");
    assert_eq!(fs.read_to_string(&quote).expect(world), "2026-12-09T14:30:00Z 6050.25 6050.50\n", "{world}");
    fs.write(&quote, "short").expect(world);
    let meta = fs.metadata(&quote).expect(world);
    assert_eq!((meta.len, meta.kind), (5, FileKind::File), "{world}: a write replaces the whole file");
    assert_eq!(fs.metadata(&dir).expect(world).kind, FileKind::Dir, "{world}");
    assert_ne!(fs.metadata(&dir).expect(world).id, meta.id, "{world}: two files, two ids");
}

#[test]
fn a_write_then_a_read_round_trips() {
    on_every_world!(write_then_read_round_trips);
}

fn missing_paths_are_not_found<W: World>(w: &W, world: &str) {
    let dir = scratch(w, "missing");
    let fs = w.fs();
    let gone = dir.join("spx.last");
    assert_eq!(fs.read(&gone).map(drop).unwrap_err().kind(), ErrorKind::NotFound, "{world}");
    assert_eq!(fs.metadata(&gone).map(drop).unwrap_err().kind(), ErrorKind::NotFound, "{world}");
    assert_eq!(fs.remove_file(&gone).unwrap_err().kind(), ErrorKind::NotFound, "{world}");
    assert_eq!(fs.read_dir(&dir).map(drop).unwrap_err().kind(), ErrorKind::NotFound, "{world}");
    assert_eq!(fs.write(&gone, "x").unwrap_err().kind(), ErrorKind::NotFound, "{world}: a write does not create its directory");
}

#[test]
fn missing_paths_are_not_found_by_every_call() {
    on_every_world!(missing_paths_are_not_found);
}

fn listing_names_each_entry_once<W: World>(w: &W, world: &str) {
    let dir = scratch(w, "listing");
    let fs = w.fs();
    fs.create_dir_all(dir.join("archive")).expect(world);
    fs.write(dir.join("spx.last"), "").expect(world);
    let mut entries = fs.read_dir(&dir).expect(world);
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(entries, [DirEntry::new("archive", FileKind::Dir), DirEntry::new("spx.last", FileKind::File)], "{world}");
}

#[test]
fn a_listing_names_each_entry_once() {
    on_every_world!(listing_names_each_entry_once);
}

fn rename_moves_and_replaces<W: World>(w: &W, world: &str) {
    let dir = scratch(w, "rename");
    let fs = w.fs();
    fs.create_dir_all(&dir).expect(world);
    let (next, last) = (dir.join("spx.next"), dir.join("spx.last"));
    fs.write(&last, "old").expect(world);
    fs.write(&next, "new").expect(world);
    fs.rename(&next, &last).expect(world);
    assert_eq!(fs.read_to_string(&last).expect(world), "new", "{world}");
    assert_eq!(fs.metadata(&next).map(drop).unwrap_err().kind(), ErrorKind::NotFound, "{world}");
    fs.remove_file(&last).expect(world);
    assert_eq!(fs.read_dir(&dir).expect(world), [], "{world}");
}

#[test]
fn a_rename_moves_the_file_and_replaces_the_target() {
    on_every_world!(rename_moves_and_replaces);
}

fn text_must_be_utf8<W: World>(w: &W, world: &str) {
    let dir = scratch(w, "utf8");
    let fs = w.fs();
    fs.create_dir_all(&dir).expect(world);
    let raw = dir.join("raw");
    fs.write(&raw, [0xff, 0xfe]).expect(world);
    assert_eq!(fs.read_to_string(&raw).unwrap_err().kind(), ErrorKind::InvalidData, "{world}");
}

#[test]
fn reading_bytes_that_are_not_utf8_as_text_is_invalid_data() {
    on_every_world!(text_must_be_utf8);
}
