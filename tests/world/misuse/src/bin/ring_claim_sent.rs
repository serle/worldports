//! error: `*const LocalOnly` cannot be sent between threads safely
use misuse::worldports::{SingleIssuer, Slot};
fn sent(slot: Slot<SingleIssuer>) { std::thread::spawn(move || slot); }
fn main() { let _ = sent; }
