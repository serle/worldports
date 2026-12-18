//! none: a call that can fail may list no failure: no test can refuse it
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "card.x", (), i32, ByCode, &[]); worldports::library_calls! { none: [x] } fn main() {}
