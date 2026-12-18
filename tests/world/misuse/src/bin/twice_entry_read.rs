//! pass: read past the clash: `card.post` is declared twice
// As `twice_site_read`, for a library's entries.
#![allow(non_camel_case_types)]
use std::panic::catch_unwind;
use misuse::*;
use worldports::{LibraryCalls, LibraryRow};
mod a { worldports::library_calls! { none: [misuse::post] } }
mod b { worldports::library_calls! { none: [misuse::post, misuse::take] } }
fn main() {
    let entries: Vec<_> = LibraryCalls::tables().iter().flat_map(|t| t.rows()).map(LibraryRow::entry).collect();
    let count = |entry: &str| entries.iter().filter(|e| **e == entry).count();
    // The conformance suite's own table is linked too, so the tables are counted by entry.
    assert_eq!((count("card.post"), count("pool.take")), (2, 1), "{entries:?}");
    let clash = LibraryCalls::check(LibraryCalls::tables()).expect_err("one entry in two tables");
    assert_eq!(clash.name, "card.post");
    for _ in 0..2 {
        assert!(catch_unwind(LibraryCalls::linked).is_err(), "the checked list answered past a clash");
    }
    let after = LibraryCalls::tables().iter().flat_map(|t| t.rows()).count();
    assert_eq!(after, entries.len(), "the unchecked tables after the checked list panicked");
    println!("read past the clash: {clash}");
}
