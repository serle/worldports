//! `library_calls!` and the library tables a binary links, which `LibraryCalls::linked()` and
//! `LibraryCalls::tables()` read.

#[cfg(all(feature = "site_tables", not(miri)))]
use std::sync::LazyLock;

use super::{
    LibraryCall,
    tables::{Clash, Origin, clash},
    typed_call::Code,
};
#[cfg(all(feature = "site_tables", not(miri)))]
use crate::__private::WORLDPORTS_LIBRARY_TABLES;

/// One entry of a library's table: what a simulator knows of the call before it is made.
#[derive(Clone, Copy, Debug)]
pub struct LibraryRow {
    entry: &'static str,
    file: Option<&'static str>,
    codes: &'static [Code],
    may_wait: bool,
    moves_ownership: bool,
}

impl LibraryRow {
    /// Returns the row of `C`, whose function is in `file`; `library_calls!` writes it.
    #[doc(hidden)]
    #[must_use]
    pub const fn __of<C: LibraryCall>(file: Option<&'static str>) -> Self {
        Self {
            entry: C::ENTRY,
            file,
            codes: C::CODES,
            may_wait: C::MAY_WAIT,
            moves_ownership: C::MOVES_OWNERSHIP,
        }
    }
    /// Returns the entry (`cuda.cuMemAlloc_v2`).
    #[must_use]
    pub const fn entry(&self) -> &'static str {
        self.entry
    }
    /// Returns the library file the function is in (`libcuda.so.1`), or `None` for the program's
    /// own code.
    #[must_use]
    pub const fn file(&self) -> Option<&'static str> {
        self.file
    }
    /// Returns the failures it may be answered with, by name.
    #[must_use]
    pub const fn codes(&self) -> &'static [Code] {
        self.codes
    }
    /// Returns whether it may wait for something outside the thread.
    #[must_use]
    pub const fn may_wait(&self) -> bool {
        self.may_wait
    }
    /// Returns whether it moves ownership.
    #[must_use]
    pub const fn moves_ownership(&self) -> bool {
        self.moves_ownership
    }
}

/// A library's table of the calls it declares, as `library_calls!` writes it
/// (`library_calls::TABLE`).
#[derive(Clone, Copy, Debug)]
pub struct LibraryCalls {
    rows: &'static [LibraryRow],
    origin: Origin,
}

impl LibraryCalls {
    /// Returns the table of these rows; `library_calls!` writes it.
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(rows: &'static [LibraryRow], origin: Origin) -> Self {
        Self { rows, origin }
    }
    /// Returns its rows.
    #[must_use]
    pub const fn rows(&self) -> &'static [LibraryRow] {
        self.rows
    }
    /// Returns every table linked into this binary, as [`Sites::linked`](super::Sites::linked)
    /// does for sites: none without the feature `site_tables`, and none under Miri.
    ///
    /// The tables of [`LibraryCalls::tables`], checked once for the binary.
    ///
    /// # Panics
    ///
    /// If two crates declare one entry, naming both. Two versions of one crate may. The panic is
    /// every caller's; a reader that must go on past a clash reads [`LibraryCalls::tables`].
    #[must_use]
    pub fn linked() -> &'static [Self] {
        #[cfg(all(feature = "site_tables", not(miri)))]
        {
            static CHECKED: LazyLock<Result<(), Clash>> = LazyLock::new(|| LibraryCalls::check(LibraryCalls::tables()));
            if let Err(clash) = &*CHECKED {
                panic!("{clash}");
            }
        }
        Self::tables()
    }

    /// Returns every table linked into this binary, as [`LibraryCalls::linked`] does, without
    /// checking them: it never panics, and two of the tables may declare one entry.
    ///
    /// For a simulator that would refuse only the test whose call is the one declared twice: it
    /// reads the tables here and checks them with [`LibraryCalls::check`], or by a rule of its
    /// own.
    ///
    /// ```
    /// use worldports::{LibraryCalls, LibraryRow};
    ///
    /// /// Whether `entry` is one library's call: it is declared, and only once.
    /// fn names_one_call(entry: &str) -> bool {
    ///     LibraryCalls::tables().iter().flat_map(|t| t.rows()).map(LibraryRow::entry).filter(|e| *e == entry).count() == 1
    /// }
    ///
    /// assert!(!names_one_call("card.no_such_call"));
    /// ```
    #[must_use]
    pub fn tables() -> &'static [Self] {
        #[cfg(all(feature = "site_tables", not(miri)))]
        {
            &WORLDPORTS_LIBRARY_TABLES
        }
        #[cfg(any(not(feature = "site_tables"), miri))]
        {
            &[]
        }
    }
    /// Checks that no two of `tables` declare one entry.
    ///
    /// # Errors
    ///
    /// The first entry two of them share, and both places.
    pub fn check(tables: &[Self]) -> Result<(), Clash> {
        let names: Vec<Vec<&'static str>> = tables.iter().map(|t| t.rows.iter().map(|r| r.entry).collect()).collect();
        clash(tables.iter().zip(&names).map(|(t, n)| (t.origin, n.as_slice())))
    }
}

/// Declares the calls a library makes through the world: checks each entry where it is written,
/// and links one row per entry into a test build (the feature `site_tables`).
///
/// ```
/// use std::{ffi::c_int, num::NonZeroI32};
///
/// use worldports::{ByCode, Call, LibraryCall};
///
/// #[allow(non_camel_case_types)]
/// pub enum post_send {}
/// impl Call for post_send { const ENTRY: &'static str = "ibverbs.post_send"; }
/// impl LibraryCall for post_send {
///     type Handle = u64;
///     type Returned = c_int;
///     type Fails = ByCode;
///     const CODES: &'static [(&'static str, NonZeroI32)] = &[("ENOMEM", NonZeroI32::new(12).unwrap())];
///     const MAY_WAIT: bool = false;
///     const MOVES_OWNERSHIP: bool = true;
/// }
///
/// worldports::library_calls! {
///     "libibverbs.so.1": [post_send],
/// }
/// # fn main() {
/// assert_eq!(library_calls::TABLE.rows()[0].entry(), "ibverbs.post_send");
/// # }
/// ```
///
/// The key is the file the functions are in, or `none` for the program's own code. A file that is
/// already a constant is given in parentheses, so that it is written once:
///
/// ```
/// # use std::{ffi::c_int, num::NonZeroI32};
/// # use worldports::{ByCode, Call, LibraryCall};
/// # #[allow(non_camel_case_types)]
/// # pub enum post_send {}
/// # impl Call for post_send { const ENTRY: &'static str = "ibverbs.post_send"; }
/// # impl LibraryCall for post_send {
/// #     type Handle = u64;
/// #     type Returned = c_int;
/// #     type Fails = ByCode;
/// #     const CODES: &'static [(&'static str, NonZeroI32)] = &[];
/// #     const MAY_WAIT: bool = false;
/// #     const MOVES_OWNERSHIP: bool = true;
/// # }
/// pub struct Ibverbs;
/// impl Ibverbs {
///     pub const SONAME: &'static str = "libibverbs.so.1";
/// }
///
/// worldports::library_calls! {
///     (Ibverbs::SONAME): [post_send],
/// }
/// # fn main() {
/// assert_eq!(library_calls::TABLE.rows()[0].file(), Some("libibverbs.so.1"));
/// # }
/// ```
///
/// The constant is read inside the table's own module, which sees the names of the module the
/// table is written in: write `crate::` paths, or names in scope there, not `self::` or `super::`.
///
/// An entry that is not `<library>.<name>` is an error here, in `cargo check`:
///
/// ```compile_fail,E0080
/// # use std::num::NonZeroI32;
/// # use worldports::{Call, CannotFail, LibraryCall};
/// pub enum Sneaky {}
/// impl Call for Sneaky { const ENTRY: &'static str = "os.sneaky"; }
/// impl LibraryCall for Sneaky {
///     type Handle = ();
///     type Returned = ();
///     type Fails = CannotFail;
///     const CODES: &'static [(&'static str, NonZeroI32)] = &[];
///     const MAY_WAIT: bool = false;
///     const MOVES_OWNERSHIP: bool = false;
/// }
/// worldports::library_calls! { none: [Sneaky] }
/// # fn main() {}
/// ```
#[macro_export]
macro_rules! library_calls {
    ($($file:tt: [$($call:ty),* $(,)?]),* $(,)?) => {
        /// This library's calls, for a simulator.
        mod library_calls {
            #[allow(unused_imports, reason = "an entry is written as it would be where the table is")]
            use super::*;
            $($(const _: () = $crate::__check_library_call::<$call>();)*)*
            /// One row per entry.
            #[allow(dead_code, reason = "a simulator reads the table; the library need not")]
            pub const TABLE: $crate::LibraryCalls = $crate::LibraryCalls::__new(&[$($($crate::LibraryRow::__of::<$call>($crate::__library_file!($file))),*),*], $crate::__Origin {
                module: ::core::module_path!(),
                version: ::core::env!("CARGO_PKG_VERSION"),
                file: ::core::file!(),
                at: (::core::line!(), ::core::column!()),
            });
            const _: () = $crate::__check_library_table(&TABLE);
            $crate::__link_library_calls!(TABLE);
        }
    };
    ($($rest:tt)*) => {
        ::core::compile_error!("library_calls! takes the library's file (a literal, or a constant in parentheses), or `none` for the program's own code, then its calls: `\"libibverbs.so.1\": [post_send, dereg_mr], none: [ring]`");
    };
}

/// The key of a `library_calls!` block.
#[doc(hidden)]
#[macro_export]
macro_rules! __library_file {
    (none) => {
        ::core::option::Option::None
    };
    ($file:literal) => {
        ::core::option::Option::Some($file)
    };
    (($file:expr)) => {{
        const FILE: &'static str = $file;
        ::core::option::Option::Some(FILE)
    }};
}

/// Links a `library_calls!` table where [`LibraryCalls::linked`] reads it.
#[cfg(feature = "site_tables")]
#[doc(hidden)]
#[macro_export]
macro_rules! __link_library_calls {
    ($table:ident) => {
        #[$crate::__private::linkme::distributed_slice($crate::__private::WORLDPORTS_LIBRARY_TABLES)]
        #[linkme(crate = $crate::__private::linkme)]
        static __WORLDPORTS_LIBRARY_CALLS: $crate::LibraryCalls = $table;
    };
}

/// Links nothing without `site_tables`.
#[cfg(not(feature = "site_tables"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __link_library_calls {
    ($table:ident) => {};
}

#[cfg(test)]
mod tests {
    use core::num::NonZeroI32;

    use super::{LibraryCalls, LibraryRow, Origin};
    use crate::{ByCode, Call, Code, LibraryCall, Sites};

    struct Post;
    impl Call for Post {
        const ENTRY: &'static str = "card.post";
    }
    impl LibraryCall for Post {
        type Handle = u64;
        type Returned = i32;
        type Fails = ByCode;
        const CODES: &'static [Code] = &[("EIO", NonZeroI32::new(5).unwrap())];
        const MAY_WAIT: bool = false;
        const MOVES_OWNERSHIP: bool = false;
    }
    const fn at(module: &'static str, version: &'static str, line: u32) -> Origin {
        Origin {
            module,
            version,
            file: "src/lib.rs",
            at: (line, 1),
        }
    }

    #[test]
    fn one_entry_belongs_to_one_library() {
        const ROWS: &[LibraryRow] = &[LibraryRow::__of::<Post>(Some("libcard.so.1"))];
        let of = |o| LibraryCalls::__new(ROWS, o);
        let refused = LibraryCalls::check(&[of(at("card::library_calls", "1.0.0", 3)), of(at("cardlike::library_calls", "1.0.0", 3))]).expect_err("two crates");
        assert_eq!(
            refused.to_string(),
            "`card.post` is declared twice: in card::library_calls (src/lib.rs:3) and in cardlike::library_calls (src/lib.rs:3)"
        );
        assert_eq!(
            LibraryCalls::check(&[of(at("card::library_calls", "1.0.0", 3)), of(at("card::library_calls", "2.0.0", 3))]),
            Ok(()),
            "two versions"
        );
        LibraryCalls::check(&[LibraryCalls::__new(
            const { &[LibraryRow::__of::<Post>(None), LibraryRow::__of::<Post>(None)] },
            at("card::library_calls", "1.0.0", 3),
        )])
        .expect_err("twice in one table");
    }

    #[test]
    fn the_unchecked_tables_are_the_linked_ones() {
        let entries = |tables: &[LibraryCalls]| tables.iter().flat_map(|t| t.rows()).map(LibraryRow::entry).collect::<Vec<_>>();
        assert_eq!(entries(LibraryCalls::tables()), entries(LibraryCalls::linked()));
        // The conformance suite's own table is linked into this crate's tests.
        assert_eq!(LibraryCalls::tables().is_empty(), cfg!(any(not(feature = "site_tables"), miri)));
        assert_eq!(LibraryCalls::check(LibraryCalls::tables()), Ok(()));
    }

    #[test]
    fn one_site_belongs_to_one_module() {
        const ROWS: &[(&str, &str)] = &[("quotes.save", "fs.sync_all")];
        let of = |o| Sites::__new(ROWS, o);
        Sites::check(&[of(at("quotes::cache::sites", "1.0.0", 3)), of(at("quotes::feed::sites", "1.0.0", 9))]).expect_err("two modules");
        Sites::check(&[of(at("quotes::cache::sites", "1.0.0", 3)), of(at("quotes::cache::sites", "1.0.0", 9))]).expect_err("two functions of one module");
        assert_eq!(
            Sites::check(&[of(at("quotes::cache::sites", "1.0.0", 3)), of(at("quotes::cache::sites", "2.0.0", 9))]),
            Ok(()),
            "two versions"
        );
        assert_eq!(
            Sites::check(&[of(at("quotes::cache::sites", "1.0.0", 3)), of(at("quotes::cache::sites", "1.0.0", 3))]),
            Ok(()),
            "one table compiled twice"
        );
    }
}
