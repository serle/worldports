//! The world tier's test package; its one test binary is `world`. The contract's README is
//! doc-tested here, where the implementation its examples run on is a dependency: the contract
//! itself depends on none.

/// The contract's README, whose examples run on `worldports_host::Host`.
#[cfg(doctest)]
#[doc = include_str!("../../../crates/worldports/README.md")]
pub struct ContractReadme;
