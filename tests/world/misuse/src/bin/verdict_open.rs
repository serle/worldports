//! error+test_util: E0004
#![allow(non_camel_case_types)]
use worldports::Verdict; fn main() { let v = Verdict::Run; match v { Verdict::Run => (), Verdict::Refuse(_) => (), Verdict::RunThenReport(_) => () } }
