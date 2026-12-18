//! error: the entry `trap.x` takes the name of a part of the world
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "trap.x", (), i32, ByCode, NOMEM); worldports::library_calls! { none: [x] } fn main() {}
