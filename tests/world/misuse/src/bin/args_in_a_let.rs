//! error: E0716
#![allow(non_camel_case_types)]
use misuse::*; fn main() { let n = 3; let call = Host.call::<post>(7).args(format_args!("{n}")); call.run(|| 0); }
