//! `Host`'s environment, `StdEnv`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::{env, ffi::OsString, path::PathBuf};

use worldports::Env;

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
