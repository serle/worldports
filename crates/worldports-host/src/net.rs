//! `Live`: `Host`'s endpoint and store, the program's own client.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::vec::Vec;

use worldports::{CallError, Endpoint, LiveEndpoint, LiveStore, Port, Store, StoreError, Table};

/// [`Host`](struct@crate::Host)'s endpoint or store: the program's live client, each call forwarded.
#[derive(Clone, Copy, Debug)]
pub struct Live<L>(pub L);
impl<P: Port, L: LiveEndpoint<P>> Endpoint<P> for Live<L> {
    #[inline]
    fn call(&self, req: P::Req) -> impl Future<Output = Result<P::Resp, CallError>> + Send {
        self.0.call(req)
    }
}

impl<T: Table, L: LiveStore<T>> Store<T> for Live<L> {
    #[inline]
    fn get(&self, key: &T::Key) -> impl Future<Output = Result<Option<T::Row>, StoreError>> + Send {
        self.0.get(key)
    }
    #[inline]
    fn put(&self, key: T::Key, row: T::Row) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.0.put(key, row)
    }
    #[inline]
    fn delete(&self, key: &T::Key) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.0.delete(key)
    }
    #[inline]
    fn scan(&self, from: &T::Key, to: &T::Key) -> impl Future<Output = Result<Vec<(T::Key, T::Row)>, StoreError>> + Send {
        self.0.scan(from, to)
    }
}
