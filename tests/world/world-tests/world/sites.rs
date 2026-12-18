//! A library's `sites!` table: its constants, its rows, the views it labels (the `unsafe` ones
//! included), and the table linked where a simulator reads it.
//!
//! Doors: `World::at` on every view kind.

use worldports::{LoadFailure, LoadFlags, Sites, World, WorldExt};
use worldports_host::Host;

use crate::Bench;

worldports::sites! {
    quotes.save: fs.write,
    quotes.cuda: loader.open,
    quotes.published: point,
}

#[test]
fn the_table_is_linked_where_a_simulator_reads_it() {
    // world-tests turns `site_tables` on, as a simulator's dependency does.
    assert!(Sites::linked().iter().any(|t| t.rows() == sites::TABLE.rows()), "{:?}", Sites::linked());
    assert_eq!(sites::TABLE.rows(), [("quotes.save", "fs.write"), ("quotes.cuda", "loader.open"), ("quotes.published", "point")]);
}

/// Loads `soname` through the labelled view, on any world.
fn load<W: World>(w: &W, soname: &core::ffi::CStr) -> Result<worldports::Library, LoadFailure> {
    // SAFETY: the library is never found (no file of that name exists), so no code is loaded.
    unsafe { w.at(sites::CUDA).open(soname, LoadFlags::standard()) }
}

#[test]
fn an_unsafe_view_is_the_labelled_call() {
    let w = Bench::new();
    assert!(matches!(load(&w, c"libworldports-absent.so.1"), Err(LoadFailure::Absent { .. })));
    assert_eq!(w.journal(), ["enter quotes.cuda loader.open", "leave"]);
    assert!(matches!(load(&Host, c"libworldports-absent.so.1"), Err(LoadFailure::Absent { .. })));
}
