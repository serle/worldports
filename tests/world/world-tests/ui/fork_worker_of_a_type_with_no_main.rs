use worldports::{Os, World};
use worldports_host::Host;

/// A type that is not a worker's program.
struct Quote;

fn main() {
    let _ = Host.os().fork_worker::<Quote>(b"SPX", &[]);
}
