//! `MemLoader`: a dynamic linker that has loaded only the main program.

use std::{ffi::c_void, ptr::NonNull, sync::OnceLock};

use worldports::{Issuer, Library, LoadedObject, Loader};

/// The bench's issuer, taken once: the tokens it makes carry it, so another world's are told
/// apart.
fn issuer() -> Issuer {
    static ISSUER: OnceLock<Issuer> = OnceLock::new();
    *ISSUER.get_or_init(Issuer::fresh)
}

/// A linker holding the main program only; `open` and `link_map` keep the contract's defaults
/// (`Absent`, and the main program alone).
#[derive(Clone, Copy, Debug, Default)]
pub struct MemLoader;

// SAFETY: it answers no address: every lookup keeps the contract's default, `None`.
unsafe impl Loader for MemLoader {
    fn issuer(&self) -> Issuer {
        issuer()
    }

    fn main_program(&self) -> Library {
        Library::new(1, issuer())
    }

    fn object_of(&self, lib: Library) -> LoadedObject {
        assert_eq!(lib.issuer(), issuer(), "a library of another world: a token is answered by the world that issued it");
        LoadedObject::new(lib.raw(), issuer(), None)
    }

    fn is_undefined_at(&self, _addr: NonNull<c_void>) -> bool {
        false
    }
}
