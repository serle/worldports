//! error: E0308
#![allow(non_camel_case_types)]
use misuse::*;
entry!(x, "card.x", (), i32, ByCode, NOMEM);
worldports::library_calls! { (7): [x] }
fn main() {}
