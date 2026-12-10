//! `Offline`: the bench's network services and data stores, none of them reachable.

use std::marker::PhantomData;

use worldports::{CallError, Endpoint, Port, Store, StoreError, Table};

/// A service or store the bench does not reach: every call answers `Unavailable`.
#[derive(Debug)]
pub struct Offline<T>(PhantomData<fn() -> T>);

impl<T> Offline<T> {
    /// Returns the unreachable service or store.
    #[must_use]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T> Default for Offline<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Port> Endpoint<P> for Offline<P> {
    async fn call(&self, req: P::Req) -> Result<P::Resp, CallError> {
        Err(CallError::Unavailable(format!("the bench reaches no service ({req:?})")))
    }
}

impl<T: Table> Store<T> for Offline<T> {
    async fn get(&self, key: &T::Key) -> Result<Option<T::Row>, StoreError> {
        Err(StoreError::Unavailable(format!("the bench keeps no store ({key:?})")))
    }

    async fn put(&self, key: T::Key, _row: T::Row) -> Result<(), StoreError> {
        Err(StoreError::Unavailable(format!("the bench keeps no store ({key:?})")))
    }

    async fn delete(&self, key: &T::Key) -> Result<(), StoreError> {
        Err(StoreError::Unavailable(format!("the bench keeps no store ({key:?})")))
    }

    async fn scan(&self, from: &T::Key, _to: &T::Key) -> Result<Vec<(T::Key, T::Row)>, StoreError> {
        Err(StoreError::Unavailable(format!("the bench keeps no store ({from:?})")))
    }
}
