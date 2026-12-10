use worldports::World;

worldports::sites! {
    quotes.save: fs.sync_all,
}

fn lock<W: World>(w: &W, file: &std::fs::File) {
    let _ = w.at(sites::SAVE).flock(file, worldports::FlockOp::EXCLUSIVE);
}

fn main() {}
