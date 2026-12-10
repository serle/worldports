//! `sites!` and the site tables a binary links, which `Sites::linked()` reads.
//!
//! Design: .notes/design/WORLDPORTS.md §06

use super::Sites;

impl Sites {
    /// Returns every table linked into this binary: each `sites!` of a crate the binary links,
    /// when worldports' feature `site_tables` is on (a simulator's test build); none without it
    /// (a release build), and none under Miri, which cannot read a link section.
    ///
    /// The rows are `(site, call entry)`: `("quotes.save", "fs.sync_all")`, or `"point"` for a
    /// point.
    #[must_use]
    pub fn linked() -> &'static [Self] {
        #[cfg(all(feature = "site_tables", not(miri)))]
        {
            &crate::__private::WORLDPORTS_SITE_TABLES
        }
        #[cfg(any(not(feature = "site_tables"), miri))]
        {
            &[]
        }
    }
}

/// Declares a library's sites: the world calls it names so a test can fault or count them, and
/// the places where it calls nothing but a test may stop it.
///
/// ```
/// use std::{io, path::Path};
///
/// use worldports::prelude::*;
///
/// worldports::sites! {
///     quotes.save: fs.write,
///     quotes.published: point,
///     quotes.before_swap: point(QuoteBatch),
/// }
///
/// /// The SPX quotes a feed handler is about to publish.
/// pub struct QuoteBatch {
///     pub quotes: Vec<f64>,
/// }
///
/// /// Writes the batch's last quote to `path`, labelled so a test can fail the write.
/// fn publish<W: World>(w: &W, path: &Path, batch: &mut QuoteBatch) -> io::Result<()> {
///     w.at(sites::BEFORE_SWAP).reach_with(batch); // a test's hook may change the batch
///     let last = batch.quotes.last().ok_or(io::ErrorKind::InvalidInput)?;
///     w.at(sites::SAVE).write(path, last.to_string())?; // the call `fs.write`, labelled
///     w.at(sites::PUBLISHED).reach(); // a place where a test may stop the program
///     Ok(())
/// }
///
/// fn main() {
///     assert_eq!(sites::TABLE.rows(), [("quotes.save", "fs.write"), ("quotes.published", "point"), ("quotes.before_swap", "point")]);
/// }
/// ```
///
/// It writes a module `sites` holding:
///
/// - one constant per row, named by the site's last segment in capitals (`sites::SAVE`), typed
///   by the call it labels (`Site<fs_calls::Write>`), so `w.at(sites::SAVE)` has that one call;
/// - `TABLE`, the table's [`Sites`], each row `(site, call entry)`;
/// - a hidden constant holding the site names as one string, `worldports-sites[…]`, for a scan
///   of the library's compiled crate (its `.rlib` metadata): no code reads it, so no binary links
///   it, in any build.
///
/// A row is `<library>.<site>: <part>.<call>`, `<library>.<site>: point`, or
/// `<library>.<site>: point(T)` for a point with a payload of type `T`, written as it would be
/// where the table is. The part is one of `fs`, `shm`, `env`, `os` and `loader`; the call is one
/// of its methods, the `unsafe` ones included. Each rule is checked at the token that breaks it:
///
/// - a site's segments are ASCII letters, digits and `_` (a test names a site in its own data);
/// - the library's name is never a part's name (`fs.save` is refused), so a name says whether it
///   is a part's call or a library's site;
/// - an unknown part or call is refused with the list of the valid ones;
/// - two sites ending in the same segment are refused: they would name one constant.
///
/// **Cost:** none in a build without the feature `site_tables`: the constants are names, and on a
/// world whose hooks do nothing (a production world's), `w.at(site).call(..)` compiles to the call.
/// With `site_tables` (a simulator's test build), `TABLE` is linked where [`Sites::linked`] reads
/// it.
#[cfg(feature = "macros")]
#[cfg_attr(docsrs, doc(cfg(feature = "macros")))]
#[macro_export]
macro_rules! sites {
    ($($rows:tt)*) => {
        $crate::__private::sites_impl! { krate: $crate; $($rows)* }
    };
}

/// Links a `sites!` table into the link section `__private::WORLDPORTS_SITE_TABLES`: `sites!`
/// writes it in every table's module.
#[cfg(feature = "site_tables")]
#[doc(hidden)]
#[macro_export]
macro_rules! __link_sites {
    ($table:ident) => {
        #[$crate::__private::linkme::distributed_slice($crate::__private::WORLDPORTS_SITE_TABLES)]
        #[linkme(crate = $crate::__private::linkme)]
        static __WORLDPORTS_SITES: $crate::Sites = $table;
    };
}

/// Links a `sites!` table: without `site_tables`, nothing, so the table stays a constant no code
/// reads and the binary carries none of it.
#[cfg(not(feature = "site_tables"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __link_sites {
    ($table:ident) => {};
}

#[cfg(all(test, feature = "macros"))]
#[cfg_attr(
    feature = "site_tables",
    expect(
        unsafe_code,
        reason = "linkme places this crate's own test table with a link section; a downstream crate's table is an external macro's and needs nothing"
    )
)]
mod tests {
    use crate::{Sites, World};

    crate::sites! {
        quotes.save: fs.sync_all,
        quotes.map: os.iommufd_map,
        quotes.published: point,
        quotes.before_swap: point(Vec<f64>),
    }

    #[test]
    fn a_table_holds_each_site_and_its_call() {
        assert_eq!(
            sites::TABLE.rows(),
            [
                ("quotes.save", "fs.sync_all"),
                ("quotes.map", "os.iommufd_map"),
                ("quotes.published", "point"),
                ("quotes.before_swap", "point")
            ]
        );
        assert_eq!(sites::SAVE.name(), "quotes.save");
        assert_eq!(format!("{:?}", sites::MAP), "quotes.map (os.iommufd_map)");
        assert_eq!(sites::__WORLDPORTS_SITE_NAMES, "worldports-sites[quotes.save quotes.map quotes.published quotes.before_swap]");
    }

    #[test]
    fn linked_tables_are_this_builds() {
        let linked: Vec<_> = Sites::linked().iter().map(Sites::rows).collect();
        if cfg!(all(feature = "site_tables", not(miri))) {
            assert_eq!(linked, [sites::TABLE.rows()]);
        } else {
            assert!(linked.is_empty());
        }
    }

    /// Only a type check: a view of each kind is reachable from a generic world.
    #[expect(dead_code, reason = "compiled for its types, never called")]
    fn views<W: World>(w: &W, batch: &mut Vec<f64>) {
        w.at(sites::PUBLISHED).reach();
        w.at(sites::BEFORE_SWAP).reach_with(batch);
    }
}
