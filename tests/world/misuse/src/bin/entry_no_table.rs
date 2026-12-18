//! error-in-build: the entry `os.sneaky` takes the name of a part of the world
#![allow(non_camel_case_types)]
use misuse::*; misuse::entry!(x, "os.sneaky", (), i32, ByCode, NOMEM); fn main() { let _ = Host.call::<x>(()).run(|| 0); }
