//! Workers: copies of the program that run one entry point, started as children by
//! `Processes::fork_worker_by`.

use core::{fmt, time::Duration};
use std::{io, vec::Vec};

use thiserror::Error;

use super::{ChildFd, Command, Processes};
use crate::world::World;

/// What a worker is asked to do: the bytes it is given, the descriptors it finds at their
/// numbers, and how long its child handle's drop waits for it.
///
/// Never put a `Timestamp` in `data`: each process anchors its clock at its own first read, so
/// the same count names another instant in the worker. Send a `Duration` or a `WallTime`.
///
/// ```
/// use worldports::{Processes, WorkerRequest};
///
/// fn request<P: Processes>() -> WorkerRequest<'static, P> {
///     WorkerRequest::new(b"SPXW 2026-12-18")
/// }
/// ```
pub struct WorkerRequest<'a, P: Processes> {
    /// The bytes the worker's `main` reads with [`WorkerStart::data`].
    pub data: &'a [u8],
    /// The descriptors the worker finds, each at its number.
    pub fds: &'a [ChildFd<'a, P>],
    /// How long dropping the worker's child handle waits for it after killing it: 1 s.
    pub drop_within: Duration,
}

impl<'a, P: Processes> WorkerRequest<'a, P> {
    /// Returns a request carrying `data`, with no descriptors and a drop bound of
    /// [`Command::DROP_WITHIN`].
    #[must_use]
    pub const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            fds: &[],
            drop_within: Command::DROP_WITHIN,
        }
    }
}

impl<P: Processes> fmt::Debug for WorkerRequest<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerRequest")
            .field("data", &self.data.len())
            .field("fds", &self.fds)
            .field("drop_within", &self.drop_within)
            .finish()
    }
}

/// What a worker's `main` is given: the request's bytes and its own copies of the request's
/// descriptors, as its world's types.
pub struct WorkerStart<P: Processes> {
    data: Vec<u8>,
    fds: Vec<P::InheritedFd>,
}

impl<P: Processes> WorkerStart<P> {
    /// Returns the start of a worker given `data` and `fds`. A world builds it in the worker,
    /// from what the request carried; a program never does.
    #[must_use]
    pub const fn new(data: Vec<u8>, fds: Vec<P::InheritedFd>) -> Self {
        Self { data, fds }
    }

    /// Returns the bytes the request carried.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Returns the worker's own copies of the request's descriptors, in the request's order,
    /// each at the number its [`ChildFd`] named.
    #[must_use]
    pub fn into_fds(self) -> Vec<P::InheritedFd> {
        self.fds
    }
}

impl<P: Processes> fmt::Debug for WorkerStart<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerStart").field("data", &self.data.len()).field("fds", &self.fds.len()).finish()
    }
}

/// The program a worker runs: a type whose associated function is the worker's `main`, and the
/// world the worker builds for itself.
///
/// The type is only a name; no value of it is made. A worker is a copy of the program started
/// from a fork server forked before `main`, so it sees the program's statics as they were at
/// start-up, and nothing travels to it but the request's bytes and descriptors.
///
/// ```
/// use std::marker::PhantomData;
///
/// use worldports::{WorkerMain, WorkerStart, prelude::*};
///
/// /// Prints the expiry it was given.
/// struct PriceExpiry<W>(PhantomData<W>);
///
/// impl<W: World + Default> WorkerMain<W::Processes> for PriceExpiry<W> {
///     type World = W;
///     fn main(_w: &W, start: WorkerStart<W::Processes>) {
///         println!("{}", String::from_utf8_lossy(start.data()));
///     }
/// }
/// ```
///
/// A closure is not a type a program can name, so it cannot be a worker's `main`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a worker's program for `{P}`",
    label = "a worker runs a type's `WorkerMain::main`",
    note = "write `struct Name;` and `impl WorkerMain<P> for Name {{ type World = ..; fn main(w: &Self::World, start: WorkerStart<P>) {{ .. }} }}`"
)]
pub trait WorkerMain<P: Processes> {
    /// The world the worker runs in, built fresh in the worker.
    type World: World<Processes = P> + Default;

    /// Runs in the worker. The worker exits with 0 when it returns and 101 when it panics.
    fn main(w: &Self::World, start: WorkerStart<P>);
}

/// Why a worker did not start, and whether one may have run anyway.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum WorkerError {
    /// No worker can be started here (no fork server, a world without workers): the caller
    /// falls back to another way, or reports it.
    #[error("no worker can be started here")]
    Unavailable(#[source] io::Error),
    /// This process is a forked copy of the one that may start workers.
    #[error("this process is a forked copy of the one that asked")]
    Forked,
    /// The start was refused; no worker ran.
    #[error("the start was refused; no worker ran")]
    Refused(#[source] io::Error),
    /// No answer came: a worker may have run. The request must not be made again.
    #[error("no answer came; a worker may have run")]
    Unanswered(#[source] io::Error),
}

impl WorkerError {
    /// Returns whether a worker may have run for the request: the request is made again only
    /// when this is `false`.
    #[must_use]
    pub const fn may_have_run(&self) -> bool {
        matches!(self, Self::Unanswered(_))
    }
}
