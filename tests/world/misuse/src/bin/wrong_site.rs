//! error: is not a library's call
#![allow(non_camel_case_types)]
use misuse::*; use worldports::WorldExt as _; worldports::sites! { quotes.save: fs.sync_all } fn main() { let _ = Host.at(sites::SAVE).call(7).run(|| 0); }
