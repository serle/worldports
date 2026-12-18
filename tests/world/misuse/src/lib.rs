//! A toy library, for the misuses in `bin/`.
#![allow(non_camel_case_types)]
use std::{io, num::NonZeroI32};
pub use worldports::{self, ByCode, Call, CannotFail, Convention, LibraryCall, MinusOneErrno, World, WorldExt};
pub use worldports_host::{self, Host};
pub type Codes = &'static [(&'static str, NonZeroI32)];
pub const NOMEM: Codes = &[("ENOMEM", NonZeroI32::new(12).unwrap())];
#[macro_export] macro_rules! entry { ($n:ident, $e:literal, $h:ty, $r:ty, $f:ty, $codes:expr) => {
    pub enum $n {} impl $crate::Call for $n { const ENTRY: &'static str = $e; }
    impl $crate::LibraryCall for $n { type Handle = $h; type Returned = $r; type Fails = $f; const CODES: $crate::Codes = $codes; const MAY_WAIT: bool = false; const MOVES_OWNERSHIP: bool = false; }
} }
entry!(post, "card.post", u64, i32, ByCode, NOMEM);
entry!(take, "pool.take", (), i32, OwnWord, NOMEM);
/// -1, and a word of the library's own. It has a `Default`, and still may not be left out.
#[derive(Default)] pub struct OwnWord(pub std::cell::Cell<i32>);
impl Convention<i32> for OwnWord { fn fail(&self, c: NonZeroI32) -> i32 { self.0.set(c.get()); -1 } fn code(&self, r: &i32) -> Option<NonZeroI32> { if *r < 0 { NonZeroI32::new(self.0.get()) } else { None } } }
pub struct Queue<W: World>(pub W);
impl<W: World> Queue<W> { #[must_use = "the call can be refused; `free_always` always runs"] pub fn free(&self) -> Freed { Freed(self.0.call::<post>(7).run(|| 0)) } }
/// An answer with no mark of its own.
pub struct Freed(pub i32);
pub fn kept() -> io::Result<()> { Ok(()) }
