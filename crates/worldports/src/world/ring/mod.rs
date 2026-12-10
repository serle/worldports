//! The completion driver's values: the claims a ring lends ([`Slot`], [`FixedFile`], [`Group`]),
//! its shape ([`RingConfig`]) and its counts ([`RingStats`]), its operations ([`RingOp`]) and
//! their completions ([`Completion`]), the NVMe passthrough values, and [`RingIdentity`] and
//! [`OpKind`], with which a world's own ring mints its claims and reads an operation.
//!
//! Every call on a ring is a method of `Os` taking the ring, which is inert. A claim holds no
//! pointer: it names a slot or a table entry only its ring can reach, and its ring refuses it once
//! stale, so the kernel never writes memory the program can read.

mod claims;
mod completion;
mod config;
mod nvme;
mod op;

pub use self::claims::{FixedFile, Group, RingIdentity, Slot};
pub use self::completion::Completion;
pub use self::config::{RingConfig, RingStats};
pub use self::nvme::{Cns, IdentifyPage, NvmeCmd, NvmeCompletion, NvmeNamespace};
pub use self::op::{OpKind, RingOp, SyncKind};
