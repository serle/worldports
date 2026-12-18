//! pass: read past the clash: `quotes.save` is declared twice
// A clash is the whole binary's, so it is read here, in a binary of its own: the unchecked
// tables hold both declarations, the check names the site, and the checked list still panics.
use std::panic::catch_unwind;
use worldports::Sites;
mod a { worldports::sites! { quotes.save: fs.sync_all } }
mod b { worldports::sites! { quotes.save: fs.sync_data, quotes.load: fs.read } }
fn main() {
    let rows: Vec<_> = Sites::tables().iter().flat_map(|t| t.rows()).copied().collect();
    let count = |site: &str| rows.iter().filter(|(name, _)| *name == site).count();
    assert_eq!((Sites::tables().len(), count("quotes.save"), count("quotes.load")), (2, 2, 1), "{rows:?}");
    let clash = Sites::check(Sites::tables()).expect_err("one site in two modules");
    assert_eq!(clash.name, "quotes.save");
    assert!(clash.first != clash.second, "{clash}");
    for _ in 0..2 {
        assert!(catch_unwind(Sites::linked).is_err(), "the checked list answered past a clash");
    }
    assert_eq!(Sites::tables().len(), 2, "the unchecked tables after the checked list panicked");
    println!("read past the clash: {clash}");
}
