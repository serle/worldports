//! The completion driver's values: the claims a ring lends ([`Slot`], [`FixedFile`], [`Group`]),
//! its shape ([`RingConfig`]) and its counts ([`RingStats`]), and [`RingIdentity`], with which a
//! world's own ring mints and reads its claims.
//!
//! Every call on a ring is a method of `Os` taking the ring, which is inert. A claim holds no
//! pointer: it names a slot or a table entry only its ring can reach, and its ring refuses it once
//! stale, so the kernel never writes memory the program can read.

mod claims;
mod config;

pub use self::claims::{FixedFile, Group, RingIdentity, Slot};
pub use self::config::{RingConfig, RingStats};
