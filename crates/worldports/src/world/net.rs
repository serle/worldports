//! The program's own network ports and data tables: `Port`, `Endpoint`, `Table`, `Store`.
//!
//! Design: .notes/design/WORLDPORTS.md §02

use std::{net::SocketAddr, string::String, vec::Vec};

use thiserror::Error;

use core::fmt;

use super::World;

/// Why a call to a port failed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CallError {
    /// The connection was reset.
    #[error("connection reset")]
    Reset,
    /// No reply in time.
    #[error("timed out")]
    Timeout,
    /// The service could not be reached, in the client's words. Text on purpose: the live
    /// client's own error type is the program's, which the contract cannot name.
    #[error("unavailable: {0}")]
    Unavailable(String),
}

/// A request/response call to a network service, as the world hands it out (`w.endpoint(Pricing,
/// addr)`): the port's live client in a world on the real network, the world's simulation in a test.
///
/// A world implements it; a program's own
/// client implements [`LiveEndpoint`].
pub trait Endpoint<P: Port>: Send + Sync {
    /// Sends `req` and waits for the reply.
    ///
    /// # Errors
    ///
    /// Resolves to a [`CallError`] when the connection is reset, no reply comes in time, or the
    /// service cannot be reached.
    fn call(&self, req: P::Req) -> impl Future<Output = Result<P::Resp, CallError>> + Send;
}

/// The program's production client for port `P`: what a world on the real network calls. The program
/// implements it, once per port.
pub trait LiveEndpoint<P: Port>: Send + Sync {
    /// Sends `req` and waits for the reply.
    ///
    /// # Errors
    ///
    /// Resolves to a [`CallError`] when the connection is reset, no reply comes in time, or the
    /// service cannot be reached.
    fn call(&self, req: P::Req) -> impl Future<Output = Result<P::Resp, CallError>> + Send;
}

/// One network dependency of the program, declared once as a unit struct: its name (its key in a
/// test's world description), its request and response, and its live client.
///
/// Later forms (synchronous calls, streams, other targets) arrive as new traits, never as new
/// required items here.
pub trait Port: Sized + 'static {
    /// The port's name, its key in a test's world description.
    const NAME: &'static str;
    /// The request.
    type Req: fmt::Debug + Send + 'static;
    /// The response.
    type Resp: fmt::Debug + Send + 'static;
    /// The production client in world `W`: its sockets and timers are the world's.
    type Live<W: World>: LiveEndpoint<Self>;
    /// Builds the live client for `addr` in world `w`.
    fn connect<W: World>(w: &W, addr: SocketAddr) -> Self::Live<W>;
}

// ---------------------------------------------------------------- Table, Store

/// Why a store call failed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StoreError {
    /// A write lost a race with another writer.
    #[error("conflict")]
    Conflict,
    /// No answer in time.
    #[error("timed out")]
    Timeout,
    /// The store could not be reached, in the client's words. Text on purpose: the live client's
    /// own error type is the program's, which the contract cannot name.
    #[error("unavailable: {0}")]
    Unavailable(String),
}

/// Keyed reads and writes to a data store, as the world hands it out (`w.store(Positions, url)`):
/// the table's live client in a world on the real network, the world's simulated table in a test.
///
/// A world implements it; a program's own client implements [`LiveStore`].
pub trait Store<T: Table>: Send + Sync {
    /// Reads the row at `key`.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    fn get(&self, key: &T::Key) -> impl Future<Output = Result<Option<T::Row>, StoreError>> + Send;
    /// Writes the row at `key`.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    fn put(&self, key: T::Key, row: T::Row) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// Removes the row at `key`.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    fn delete(&self, key: &T::Key) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// Reads the rows from `from` to `to`, in key order.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    #[expect(clippy::type_complexity, reason = "the signature is the contract; an alias would be one more name to learn")]
    fn scan(&self, from: &T::Key, to: &T::Key) -> impl Future<Output = Result<Vec<(T::Key, T::Row)>, StoreError>> + Send;
}

/// The program's production client for table `T`: what a world on the real network calls. The program implements
/// it, once per table.
pub trait LiveStore<T: Table>: Send + Sync {
    /// Reads the row at `key`.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    fn get(&self, key: &T::Key) -> impl Future<Output = Result<Option<T::Row>, StoreError>> + Send;
    /// Writes the row at `key`.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    fn put(&self, key: T::Key, row: T::Row) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// Removes the row at `key`.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    fn delete(&self, key: &T::Key) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// Reads the rows from `from` to `to`, in key order.
    ///
    /// # Errors
    ///
    /// Resolves to a [`StoreError`] when a write loses a race, no answer comes in time, or the
    /// store cannot be reached.
    #[expect(clippy::type_complexity, reason = "the signature is the contract; an alias would be one more name to learn")]
    fn scan(&self, from: &T::Key, to: &T::Key) -> impl Future<Output = Result<Vec<(T::Key, T::Row)>, StoreError>> + Send;
}

/// One data dependency of the program, declared once as a unit struct: its name (its key in a test's
/// world description), its key and row, and its live client.
///
/// Later forms arrive as new traits, never as new required items here.
pub trait Table: Sized + 'static {
    /// The table's name, its key in a test's world description.
    const NAME: &'static str;
    /// The key.
    type Key: fmt::Debug + Send + Sync + 'static;
    /// The row.
    type Row: fmt::Debug + Send + 'static;
    /// The production client in world `W`: its sockets and timers are the world's.
    type Live<W: World>: LiveStore<Self>;
    /// Builds the live client for `url` in world `w`.
    fn connect<W: World>(w: &W, url: &str) -> Self::Live<W>;
}
