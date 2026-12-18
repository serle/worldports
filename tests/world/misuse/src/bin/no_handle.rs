//! error: E0061
#![allow(non_camel_case_types)]
use misuse::*; fn main() { let _ = Host.call::<post>().run(|| 0); }
