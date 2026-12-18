//! error: E0433
#![allow(non_camel_case_types)]
// A table is a module of its own, and a module does not see the names of the function it is
// written in: the alias stands at module level.
mod card { pub use misuse::post; }
fn main() { use card as rdma; misuse::worldports::sites! { quotes.publish: rdma.post } let _ = sites::PUBLISH; }
