//! error: the entry `card.flush` cannot fail (its convention says so), and lists `CODES`
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(flush, "card.flush", (), i32, CannotFail, NOMEM); worldports::library_calls! { none: [flush] } fn main() {}
