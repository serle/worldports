//! The environment part: `Env`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::{ffi::OsString, path::PathBuf, string::String, vec::Vec};

/// The environment variables, read only.
///
/// Setting a variable is `unsafe` in Rust 2024, because another thread may read the
/// environment at the same moment; a child process that needs a variable is given it when it
/// is spawned.
///
/// A test that replaces the environment implements `var_os` and `vars`; `var` and `temp_dir`
/// follow from `var_os`.
///
/// ```
/// use std::ffi::OsString;
///
/// use worldports::prelude::*;
///
/// /// An environment with one variable.
/// #[derive(Clone)]
/// struct FeedDir(String);
///
/// impl Env for FeedDir {
///     fn var_os(&self, key: &str) -> Option<OsString> {
///         (key == "SPX_FEED_DIR").then(|| self.0.clone().into())
///     }
///     fn vars(&self) -> Vec<(OsString, OsString)> {
///         vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
///     }
/// }
///
/// assert_eq!(FeedDir("/srv/feeds".into()).var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
/// assert_eq!(FeedDir("/srv/feeds".into()).temp_dir(), std::path::Path::new("/tmp"));
/// ```
#[diagnostic::on_unimplemented(message = "`{Self}` is not an environment part: it does not implement `Env`", label = "an environment part implements `var_os` and `vars`")]
pub trait Env: Clone + Send + Sync {
    /// Returns the variable, or `None` when it is unset.
    fn var_os(&self, key: &str) -> Option<OsString>;

    /// Returns the variable as UTF-8, or `None` when it is unset or not UTF-8.
    fn var(&self, key: &str) -> Option<String> {
        self.var_os(key)?.into_string().ok()
    }

    /// Returns every variable.
    fn vars(&self) -> Vec<(OsString, OsString)>;

    /// Returns the directory for temporary files, by `std::env::temp_dir`'s rule on Linux:
    /// `TMPDIR` when it is set, else `/tmp`.
    fn temp_dir(&self) -> PathBuf {
        self.var_os("TMPDIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
    }
}
