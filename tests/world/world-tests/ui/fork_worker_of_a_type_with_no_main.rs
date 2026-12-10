use worldports::{Clock, Processes, World, WorkerRequest};
use worldports_host::Host;

/// A type that is not a worker's program.
struct Quote;

fn main() {
    let soon = Host.clock().now();
    let _ = Host.processes().fork_worker_by::<Quote>(&WorkerRequest::new(b"SPX"), soon);
}
