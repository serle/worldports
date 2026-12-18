//! none: a file that is already a constant is given in parentheses
#![allow(non_camel_case_types)]
use misuse::*;
pub trait Library { const SONAME: &'static str; }
pub struct Card;
impl Library for Card { const SONAME: &'static str = "libcard.so.1"; }
entry!(x, "card.x", (), i32, ByCode, NOMEM);
worldports::library_calls! { (<Card as Library>::SONAME): [x] }
fn main() { assert_eq!(library_calls::TABLE.rows()[0].file(), Some("libcard.so.1")); }
