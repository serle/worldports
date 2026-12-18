//! error: the entry `card.flush` returns nothing, so it cannot report a failure
#![allow(non_camel_case_types)]
use misuse::*; mod m { use misuse::*; misuse::entry!(flush, "card.flush", (), (), Nothing, &[]); pub struct Nothing; impl Convention<()> for Nothing { fn fail(&self, _: std::num::NonZeroI32) {} fn code(&self, _: &()) -> Option<std::num::NonZeroI32> { None } } worldports::library_calls! { none: [flush] } } fn main() { let _ = kept(); }
