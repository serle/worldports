use worldports::{Clock, Processes, World, WorkerRequest, WorkerStart};
use worldports_host::Host;

fn main() {
    let soon = Host.clock().now();
    let _ = Host.processes().fork_worker_by(|_: WorkerStart<_>| println!("SPX"), &WorkerRequest::new(b""), soon);
}
