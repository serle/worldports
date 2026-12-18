//! error: the entry `card.x` is given twice in one `library_calls!`
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "card.x", (), i32, ByCode, NOMEM); misuse::entry!(y, "card.x", (), i32, ByCode, NOMEM); worldports::library_calls! { none: [x], "libcard.so": [y] } fn main() {}
