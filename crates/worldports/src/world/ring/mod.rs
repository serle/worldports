//! The completion driver's values: the claims a ring lends ([`Slot`], [`FixedFile`], [`Group`],
//! [`BufferIndex`] and the [`FixedSlice`]s inside it),
//! its shape ([`RingConfig`]) and its counts ([`RingStats`]), its operations ([`RingOp`]) and
//! their completions ([`Completion`]), the NVMe passthrough values, and [`RingIdentity`] and
//! [`OpKind`], with which a world's own ring mints its claims and reads an operation; and a
//! single-issuer ring's zero-copy receive queues ([`ZcrxQueue`], [`ZcrxBuf`]).
//!
//! Every call on a ring is a method of `Os` taking the ring, which is inert. A claim holds no
//! pointer: it names a slot or a table entry only its ring can reach, and its ring refuses it once
//! stale, so the kernel never writes memory the program can read.

mod claims;
mod completion;
mod config;
mod fixed;
mod issuer;
mod nvme;
mod op;
mod zcrx;

pub use self::claims::{BufferIndex, BufferRelease, FixedFile, Group, RingId, RingIdentity, Slot};
pub use self::completion::Completion;
pub use self::config::{RingConfig, RingStats, SqPoll};
pub use self::fixed::{DioAlign, FixedSlice};
pub use self::issuer::{AnyThread, OtherIssuer, Polled, PolledRefusal, RingIssuer, SingleIssuer};
pub use self::nvme::{Cns, IdentifyPage, NvmeCmd, NvmeCompletion, NvmeNamespace};
pub use self::op::{OpKind, RingOp, SyncKind};
pub use self::zcrx::{ZcrxBuf, ZcrxConfig, ZcrxQueue};
