//! run: `card.post` is declared twice
#![allow(non_camel_case_types)]
use misuse::*;
mod a { worldports::library_calls! { none: [misuse::post] } }
mod b { worldports::library_calls! { none: [misuse::post] } }
fn main() { println!("{}", worldports::LibraryCalls::linked().len()); }
