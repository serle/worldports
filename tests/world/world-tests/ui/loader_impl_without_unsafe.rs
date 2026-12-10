use std::{ffi::c_void, ptr::NonNull};

use worldports::{Issuer, Library, LoadedObject, Loader};

/// A double that would answer any address it likes: refused unless it promises not to.
#[derive(Clone)]
struct Fake(Issuer);

impl Loader for Fake {
    fn main_program(&self) -> Library {
        Library::new(0, self.0)
    }
    fn object_of(&self, lib: Library) -> LoadedObject {
        LoadedObject::new(lib.raw(), self.0, None)
    }
    fn is_undefined_at(&self, _: NonNull<c_void>) -> bool {
        false
    }
}

fn main() {}
