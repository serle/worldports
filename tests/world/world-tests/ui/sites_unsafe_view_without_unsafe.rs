use worldports::{LoadFlags, World, WorldExt};

worldports::sites! {
    quotes.cuda: loader.open,
}

fn load<W: World>(w: &W) {
    let _ = w.at(sites::CUDA).open(c"libcuda.so.1", LoadFlags::standard());
}

fn main() {}
