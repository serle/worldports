//! error: the entry `card.x` lists a failure with no name
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "card.x", (), i32, ByCode, &[("", std::num::NonZeroI32::new(12).unwrap())]); worldports::library_calls! { none: [x] } fn main() {}
