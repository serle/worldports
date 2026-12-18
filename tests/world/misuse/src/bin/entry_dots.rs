//! error: the entry `a.b.c` is not `<library>.<name>`: it has one dot
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "a.b.c", (), i32, ByCode, NOMEM); worldports::library_calls! { none: [x] } fn main() {}
