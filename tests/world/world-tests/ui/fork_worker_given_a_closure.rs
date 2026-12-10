use worldports::{Os, World, WorkerStart};
use worldports_host::Host;

fn main() {
    let _ = Host.os().fork_worker(|_: WorkerStart<_>| println!("SPX"), b"", &[]);
}
