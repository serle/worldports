//! `sites!` and the site tables a binary links, which `Sites::linked()` and `Sites::tables()`
//! read.

#[cfg(all(feature = "site_tables", not(miri)))]
use std::sync::LazyLock;

use thiserror::Error;

#[cfg(all(feature = "site_tables", not(miri)))]
use crate::__private::WORLDPORTS_SITE_TABLES;

/// Where a table was written, and in which version of its crate: what tells two tables of one
/// name apart from one table linked twice.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    /// `module_path!()`.
    pub module: &'static str,
    /// `env!("CARGO_PKG_VERSION")`.
    pub version: &'static str,
    /// `file!()`.
    pub file: &'static str,
    /// `line!()` and `column!()`.
    pub at: (u32, u32),
}

impl Origin {
    /// Whether the two tables are one library's: two versions of one crate linked together, or
    /// one table compiled twice (a crate's unit tests, and the crate itself under a helper's
    /// dependency).
    pub(super) fn same_library(&self, other: &Self) -> bool {
        let name = |o: &Self| o.module.split("::").next().map(str::to_owned);
        name(self) == name(other) && (self.version != other.version || (self.file == other.file && self.at == other.at))
    }
    fn place(&self) -> String {
        format!("{} ({}:{})", self.module, self.file, self.at.0)
    }
}

/// One name written in two places: a site in two modules, or an entry in two libraries. A count
/// of it would count both.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("`{name}` is declared twice: in {first} and in {second}")]
#[non_exhaustive]
pub struct Clash {
    /// The site or the entry.
    pub name: &'static str,
    /// Where it is declared, and where again.
    pub first: String,
    /// The second place.
    pub second: String,
}

/// Finds a name two tables share that are not one library's.
pub(super) fn clash<'a>(tables: impl Iterator<Item = (Origin, &'a [&'static str])>) -> Result<(), Clash> {
    let mut seen: Vec<(&'static str, Origin)> = vec![];
    for (origin, names) in tables {
        let before = seen.len();
        for name in names {
            if let Some((_, first)) = seen[..before].iter().find(|(n, o)| n == name && !o.same_library(&origin)) {
                return Err(Clash {
                    name,
                    first: first.place(),
                    second: origin.place(),
                });
            }
            if seen[before..].iter().any(|(n, _)| n == name) {
                return Err(Clash {
                    name,
                    first: origin.place(),
                    second: origin.place(),
                });
            }
            seen.push((name, origin));
        }
    }
    Ok(())
}

/// A library's table of sites, as `sites!` writes it (`sites::TABLE`): each site's name and the
/// catalogue entry of the call it labels.
///
/// A test world reads a library's table to check that a fault it is given names a real site.
#[derive(Clone, Copy, Debug)]
pub struct Sites {
    rows: &'static [(&'static str, &'static str)],
    origin: Origin,
}

impl Sites {
    /// Returns the table of these rows; `sites!` writes it.
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(rows: &'static [(&'static str, &'static str)], origin: Origin) -> Self {
        Self { rows, origin }
    }
    /// Returns each site's name and its call's catalogue entry (`("quotes.save",
    /// "fs.sync_all")`).
    #[must_use]
    pub const fn rows(&self) -> &'static [(&'static str, &'static str)] {
        self.rows
    }

    /// Returns every table linked into this binary: each `sites!` of a crate the binary links,
    /// when worldports' feature `site_tables` is on (a simulator's test build); none without it
    /// (a release build), and none under Miri, which cannot read a link section.
    ///
    /// The tables of [`Sites::tables`], checked once for the binary.
    ///
    /// # Panics
    ///
    /// If two modules declare one name, naming both: a fault on it would count both. Two versions
    /// of one library, linked together, may share theirs. The panic is every caller's, in every
    /// test of the binary; a reader that must go on past a clash reads [`Sites::tables`].
    #[must_use]
    pub fn linked() -> &'static [Self] {
        #[cfg(all(feature = "site_tables", not(miri)))]
        {
            static CHECKED: LazyLock<Result<(), Clash>> = LazyLock::new(|| Sites::check(Sites::tables()));
            if let Err(clash) = &*CHECKED {
                panic!("{clash}");
            }
        }
        Self::tables()
    }

    /// Returns every table linked into this binary, as [`Sites::linked`] does, without checking
    /// them: it never panics, and two of the tables may declare one name.
    ///
    /// A test binary links every fixture it has, so one clash would fail every test that reads a
    /// site. A simulator that would refuse only the test naming the clashing site reads the
    /// tables here and checks them with [`Sites::check`], or by a rule of its own.
    ///
    /// ```
    /// use worldports::Sites;
    ///
    /// /// Whether a fault on `site` reaches one call: the site is declared, and only once. A
    /// /// simulator refuses a test for which this is false, and runs the others.
    /// fn names_one_site(site: &str) -> bool {
    ///     Sites::tables().iter().flat_map(|t| t.rows()).filter(|(name, _)| *name == site).count() == 1
    /// }
    ///
    /// assert!(!names_one_site("quotes.no_such_site"));
    /// ```
    #[must_use]
    pub fn tables() -> &'static [Self] {
        #[cfg(all(feature = "site_tables", not(miri)))]
        {
            &WORLDPORTS_SITE_TABLES
        }
        #[cfg(any(not(feature = "site_tables"), miri))]
        {
            &[]
        }
    }

    /// Checks that no two of `tables` declare one name.
    ///
    /// # Errors
    ///
    /// The first name two of them share, and both places.
    pub fn check(tables: &[Self]) -> Result<(), Clash> {
        let names: Vec<Vec<&'static str>> = tables.iter().map(|t| t.rows.iter().map(|r| r.0).collect()).collect();
        clash(tables.iter().zip(&names).map(|(t, n)| (t.origin, n.as_slice())))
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
/// It writes a private module `sites`, seen where the table is and below, holding:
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
    use crate::{Sites, World, WorldExt};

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

    #[test]
    fn the_unchecked_tables_are_the_linked_ones() {
        let (tables, linked): (Vec<_>, Vec<_>) = (Sites::tables().iter().map(Sites::rows).collect(), Sites::linked().iter().map(Sites::rows).collect());
        assert_eq!(tables, linked);
        assert_eq!(tables.is_empty(), cfg!(any(not(feature = "site_tables"), miri)));
        assert_eq!(Sites::check(Sites::tables()), Ok(()));
    }

    /// Only a type check: a view of each kind is reachable from a generic world.
    #[expect(dead_code, reason = "compiled for its types, never called")]
    fn views<W: World>(w: &W, batch: &mut Vec<f64>) {
        w.at(sites::PUBLISHED).reach();
        w.at(sites::BEFORE_SWAP).reach_with(batch);
    }
}
