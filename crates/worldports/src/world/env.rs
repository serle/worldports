//! The environment part: `Env`, and `Host`'s `StdEnv`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::{env, ffi::OsString, path::PathBuf};

/// The environment variables, read only.
///
/// Setting a variable is `unsafe` in Rust 2024, because another thread may read the
/// environment at the same moment; a child process that needs a variable is given it when it
/// is spawned.
///
/// A test that replaces the environment implements the three required calls; `temp_dir` follows
/// from `var_os`.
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
///     fn var(&self, key: &str) -> Option<String> {
///         (key == "SPX_FEED_DIR").then(|| self.0.clone())
///     }
///     fn var_os(&self, key: &str) -> Option<OsString> {
///         self.var(key).map(OsString::from)
///     }
///     fn vars(&self) -> Vec<(OsString, OsString)> {
///         vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
///     }
/// }
///
/// assert_eq!(FeedDir("/srv/feeds".into()).var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
/// assert_eq!(FeedDir("/srv/feeds".into()).temp_dir(), std::path::Path::new("/tmp"));
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an environment part: it does not implement `Env`",
    label = "an environment part implements `var`, `var_os` and `vars`"
)]
pub trait Env: Clone + Send + Sync {
    /// Returns the variable as UTF-8, or `None` when it is unset or not UTF-8.
    fn var(&self, key: &str) -> Option<String>;

    /// Returns the variable, or `None` when it is unset.
    fn var_os(&self, key: &str) -> Option<OsString>;

    /// Returns every variable.
    fn vars(&self) -> Vec<(OsString, OsString)>;

    /// Returns the directory for temporary files, by `std::env::temp_dir`'s rule on Linux:
    /// `TMPDIR` when it is set, else `/tmp`.
    fn temp_dir(&self) -> PathBuf {
        self.var_os("TMPDIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
    }
}

/// [`Host`](struct@crate::Host)'s environment: `std::env`. Zero-sized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdEnv;

impl Env for StdEnv {
    #[inline]
    fn var(&self, key: &str) -> Option<String> {
        env::var(key).ok()
    }

    #[inline]
    fn var_os(&self, key: &str) -> Option<OsString> {
        env::var_os(key)
    }

    #[inline]
    fn vars(&self) -> Vec<(OsString, OsString)> {
        env::vars_os().collect()
    }

    #[inline]
    fn temp_dir(&self) -> PathBuf {
        env::temp_dir()
    }
}
