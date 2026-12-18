//! error: E0603
#![allow(non_camel_case_types)]
mod cache { worldports::sites! { quotes.save: fs.sync_all } } fn main() { let _ = cache::sites::SAVE; }
