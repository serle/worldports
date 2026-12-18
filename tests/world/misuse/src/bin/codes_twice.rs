//! error: the entry `card.x` lists one failure twice in `CODES`
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "card.x", (), i32, ByCode, &[("ENOMEM", std::num::NonZeroI32::new(12).unwrap()), ("ENOMEM", std::num::NonZeroI32::new(5).unwrap())]); worldports::library_calls! { none: [x] } fn main() {}
