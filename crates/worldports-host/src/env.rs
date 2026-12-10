//! `Host`'s environment, `StdEnv`.

use std::{env, ffi::OsString, io, path::PathBuf};

use worldports::Env;

/// [`Host`](struct@crate::Host)'s environment: `std::env`. Zero-sized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdEnv;

impl Env for StdEnv {
    #[inline]
    fn args_os(&self) -> Vec<OsString> {
        env::args_os().collect()
    }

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

    #[inline]
    fn current_dir(&self) -> io::Result<PathBuf> {
        env::current_dir()
    }
}
