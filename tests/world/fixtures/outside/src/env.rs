//! `MapEnv`: an environment a test fills.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    sync::{Arc, Mutex, PoisonError},
};

use worldports::Env;

/// An environment a test fills, shared by every clone.
#[derive(Clone, Debug, Default)]
pub struct MapEnv(Arc<Mutex<BTreeMap<String, String>>>);

impl MapEnv {
    /// Sets `key` to `value`.
    pub fn set(&self, key: &str, value: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(key.into(), value.into());
    }
}

impl Env for MapEnv {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(key).map(OsString::from)
    }

    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(k, v)| (k.into(), v.into())).collect()
    }
}
