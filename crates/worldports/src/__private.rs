//! What the macros' expansions name: not part of the API, and changed in any release.

#[cfg(feature = "site_tables")]
pub use linkme;
#[cfg(feature = "macros")]
pub use worldports_macros::sites_impl;

#[cfg(feature = "site_tables")]
use crate::{LibraryCalls, Sites};

/// The link section each `sites!` table joins (`site_tables` only); `Sites::linked()` reads it.
/// Named for this crate: linkme refuses two slices of one name in a binary.
#[cfg(feature = "site_tables")]
#[linkme::distributed_slice]
pub static WORLDPORTS_SITE_TABLES: [Sites];

/// The link section each `library_calls!` table joins; `LibraryCalls::linked()` reads it.
#[cfg(feature = "site_tables")]
#[linkme::distributed_slice]
pub static WORLDPORTS_LIBRARY_TABLES: [LibraryCalls];
