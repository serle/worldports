//! error: E0308
#![allow(non_camel_case_types)]
use misuse::*; fn main() { let _ = Host.call::<post>("seven").run(|| 0); }
