//! error: the entry `stub post.x y` is not `<library>.<name>`
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "stub post.x y", (), i32, ByCode, NOMEM); worldports::library_calls! { none: [x] } fn main() {}
