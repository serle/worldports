//! error: the entry `Stub.Post` is not `<library>.<name>`
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "Stub.Post", (), i32, ByCode, NOMEM); worldports::library_calls! { none: [x] } fn main() {}
