use worldports::{LoadFailure, LoadFlags, Library, Loader, World};

/// A set loads every member's initialisers: opening one is refused outside an `unsafe` block.
fn storage<W: World>(w: &W) -> Result<Library, LoadFailure> {
    w.loader().open_set(&[c"libblock_nvme.so.4", c"libblock_env.so.4"], LoadFlags::standard())
}

fn main() {}
