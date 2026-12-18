//! error: the entry `os.sneaky` takes the name of a part of the world
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "os.sneaky", (), i32, ByCode, NOMEM); worldports::library_calls! { none: [x] } fn main() {}
